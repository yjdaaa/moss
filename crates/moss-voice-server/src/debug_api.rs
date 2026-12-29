//! VA2 #4–#5 / VC1 / VC2 本机调试 HTTP 入口（仅监听 `127.0.0.1`）。
//!
//! 严格分层：位于语音服务侧 `moss-voice-server`，与激光域（`laser-api`）互不依赖；
//! 独立于全网卡 OTA/HTTP 路由（`0.0.0.0:8003`）之外单独监听本机回环地址。
//!
//! 安全门禁：
//! 1. 仅绑定 `127.0.0.1`，并在处理入口再次校验 `ConnectInfo<SocketAddr>` 为回环地址；
//! 2. 拒绝任何带 `Origin` 请求头的浏览器跨源访问；
//! 3. 要求 `debug_text_inject_enabled` 开启、令牌未过期（24 小时自动作废）、且 `Authorization: Bearer <token>` 常量时间匹配；
//! 4. 仅提供受限联调操作：列出在线设备、文字注入（恒带 `simulated = true`）、测试时间窗（VC1）、
//!    时间窗内数字音频注入对照（VC2）、查询轮次明细、启停本次过程记录归档；
//!    不提供直接调用工具、修改其他设置或下发设备命令的接口。

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::Shared;

/// 本机调试入口默认回环端口（被占用时回退系统分配端口并写入运行目录元数据文件）。
pub const DEFAULT_DEBUG_PORT: u16 = 18009;
/// 调试令牌最长有效期：24 小时（秒）。
pub const DEBUG_TOKEN_TTL_SECS: u64 = 24 * 60 * 60;
/// VC1 测试时间窗默认最长时长（分钟）。
pub const DEFAULT_BENCH_WINDOW_MINUTES: u32 = 30;
/// VC1 测试时间窗硬上限（分钟）。
pub const MAX_BENCH_WINDOW_MINUTES: u32 = 60;
/// VC2 数字注入音频单次最长时长（秒）。
const MAX_INJECT_AUDIO_SECS: usize = 30;

/// VC1 单台设备的测试时间窗视图（用于桌面端红标、调试接口返回与日志记录）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchWindowView {
    pub device_id: String,
    pub session_id: String,
    pub active: bool,
    pub opened_at: u64,
    pub expires_at: u64,
    pub max_minutes: u32,
}

/// VC1 / n146 测试时间窗关闭原因类别（只读返回给调试入口，区分设备断开与用户/超时/策略终止）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BenchWindowCloseReason {
    /// 桌面“立即结束测试”按钮手动终止。
    UserStopped,
    /// 测试脚本主动调用关闭接口（`POST /debug/v1/bench-window` `action: "close"`）。
    ScriptClosed,
    /// 设备连接断开（含退出语料关闭 WebSocket 或被新会话替换）。
    DeviceDisconnected,
    /// 设备授权已撤销。
    DeviceRevoked,
    /// 设备已从列表移除。
    DeviceRemoved,
    /// 时间窗到达 `max_minutes` 最长时长自动关闭。
    Expired,
    /// 调试开关关闭。
    DebugDisabled,
    /// 调试令牌满 24 小时失效。
    TokenExpired,
}

/// VC1 / n146 单台设备最近一次测试时间窗关闭记录（只读）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchWindowCloseRecord {
    pub device_id: String,
    pub session_id: String,
    pub reason: BenchWindowCloseReason,
    pub closed_at: u64,
}

#[derive(Debug, Clone)]
struct BenchWindowEntry {
    device_id: String,
    session_id: String,
    opened_at: u64,
    expires_at: u64,
    max_minutes: u32,
    deadline: Instant,
}

impl BenchWindowEntry {
    fn to_view(&self, active: bool) -> BenchWindowView {
        BenchWindowView {
            device_id: self.device_id.clone(),
            session_id: self.session_id.clone(),
            active,
            opened_at: self.opened_at,
            expires_at: self.expires_at,
            max_minutes: self.max_minutes,
        }
    }

    fn to_close_record(
        &self,
        reason: BenchWindowCloseReason,
        closed_at: u64,
    ) -> BenchWindowCloseRecord {
        BenchWindowCloseRecord {
            device_id: self.device_id.clone(),
            session_id: self.session_id.clone(),
            reason,
            closed_at,
        }
    }
}

/// VC1 / n150 离线预开窗（待设备接入即锁定）视图。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingBenchWindowView {
    pub device_id: String,
    pub max_minutes: u32,
    pub armed_at: u64,
    pub wait_expires_at: u64,
}

/// VC1 / n150 开窗返回：在线设备立即生效，离线预开窗等待设备接入即锁定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchWindowOpenOutcome {
    Active(BenchWindowView),
    Pending(PendingBenchWindowView),
}

#[derive(Debug, Clone)]
struct PendingBenchWindow {
    device_id: String,
    max_minutes: u32,
    armed_at: u64,
    wait_expires_at: u64,
    wait_deadline: Instant,
}

impl PendingBenchWindow {
    fn to_view(&self) -> PendingBenchWindowView {
        PendingBenchWindowView {
            device_id: self.device_id.clone(),
            max_minutes: self.max_minutes,
            armed_at: self.armed_at,
            wait_expires_at: self.wait_expires_at,
        }
    }
}

#[derive(Debug, Default)]
struct BenchWindowStoreInner {
    entries: BTreeMap<String, BenchWindowEntry>,
    pending: BTreeMap<String, PendingBenchWindow>,
    last_closed: BTreeMap<String, BenchWindowCloseRecord>,
    /// 用户在桌面点击“立即结束测试”后的全局阻断标记：在桌面重新开启联调开关前，禁止脚本重开或通过 `*` 挂载任何设备。
    user_stopped: bool,
}

/// VC1 按设备维度管理的测试时间窗状态存储（含每台设备最近一次关窗原因记录）。
#[derive(Clone)]
pub struct BenchWindowStore {
    inner: Arc<Mutex<BenchWindowStoreInner>>,
    now_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Default for BenchWindowStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BenchWindowStore {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(BenchWindowStoreInner::default())),
            now_fn: Arc::new(crate::unix_now),
        }
    }

    #[cfg(test)]
    pub fn with_clock(now_fn: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(BenchWindowStoreInner::default())),
            now_fn,
        }
    }

    pub fn open(&self, device_id: &str, session_id: &str, max_minutes: u32) -> BenchWindowView {
        let clamped = max_minutes.clamp(1, MAX_BENCH_WINDOW_MINUTES);
        let ttl = Duration::from_secs(u64::from(clamped) * 60);
        self.open_internal(device_id, session_id, clamped, ttl)
    }

    #[cfg(test)]
    pub fn open_with_duration(
        &self,
        device_id: &str,
        session_id: &str,
        ttl: Duration,
    ) -> BenchWindowView {
        self.open_internal(device_id, session_id, 1, ttl)
    }

    fn open_internal(
        &self,
        device_id: &str,
        session_id: &str,
        max_minutes: u32,
        ttl: Duration,
    ) -> BenchWindowView {
        let now = (self.now_fn)();
        let expires_at = now.saturating_add(ttl.as_secs().max(1));
        let entry = BenchWindowEntry {
            device_id: device_id.to_owned(),
            session_id: session_id.to_owned(),
            opened_at: now,
            expires_at,
            max_minutes,
            deadline: Instant::now() + ttl,
        };
        let view = entry.to_view(true);
        if let Ok(mut guard) = self.inner.lock() {
            guard.entries.insert(device_id.to_owned(), entry);
        }
        view
    }

    /// 开窗竞态回滚：窗口并未真正对外生效，仅撤销活动条目而不覆盖最近一次关窗记录。
    pub fn rollback_if_session(&self, device_id: &str, session_id: &str) -> bool {
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if guard
            .entries
            .get(device_id)
            .is_some_and(|e| e.session_id == session_id)
        {
            guard.entries.remove(device_id);
            true
        } else {
            false
        }
    }

    pub fn close(
        &self,
        device_id: &str,
        reason: BenchWindowCloseReason,
    ) -> Option<BenchWindowView> {
        self.close_with_session(device_id, None, reason).0
    }

    /// 关闭指定设备的测试时间窗并清理其离线预开窗。
    ///
    /// 当 `reason == BenchWindowCloseReason::UserStopped` 时，同时置全局 `user_stopped = true` 并清空全部待激活预开窗，
    /// 使脚本在桌面重新开启调试授权前无法重开任何设备或通过通配 `*` 挂载其他设备。
    pub fn close_with_session(
        &self,
        device_id: &str,
        current_session_id: Option<&str>,
        reason: BenchWindowCloseReason,
    ) -> (Option<BenchWindowView>, bool) {
        let now = (self.now_fn)();
        let Ok(mut guard) = self.inner.lock() else {
            return (None, false);
        };
        let mut cancelled_pending = guard.pending.remove(device_id).is_some();
        if reason == BenchWindowCloseReason::UserStopped {
            guard.user_stopped = true;
            cancelled_pending |= !guard.pending.is_empty();
            guard.pending.clear();
        }
        if let Some(entry) = guard.entries.remove(device_id) {
            guard
                .last_closed
                .insert(device_id.to_owned(), entry.to_close_record(reason, now));
            return (Some(entry.to_view(false)), true);
        }
        if reason == BenchWindowCloseReason::UserStopped {
            let sid = current_session_id
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    guard
                        .last_closed
                        .get(device_id)
                        .map(|rec| rec.session_id.clone())
                })
                .unwrap_or_default();
            guard.last_closed.insert(
                device_id.to_owned(),
                BenchWindowCloseRecord {
                    device_id: device_id.to_owned(),
                    session_id: sid,
                    reason: BenchWindowCloseReason::UserStopped,
                    closed_at: now,
                },
            );
            return (None, true);
        }
        (None, cancelled_pending)
    }

    /// 是否处于用户在桌面点击“立即结束测试”后的全局阻断状态（或该设备最近一次关窗为 `UserStopped`）。
    pub fn is_user_stopped(&self, device_id: &str) -> bool {
        self.inner.lock().ok().is_some_and(|guard| {
            guard.user_stopped
                || guard
                    .last_closed
                    .get(device_id)
                    .is_some_and(|rec| rec.reason == BenchWindowCloseReason::UserStopped)
        })
    }

    /// 用户在桌面重新开启调试授权时清除全局与单设备 `user_stopped` 阻断标记。
    pub fn clear_user_stopped(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.user_stopped = false;
            guard
                .last_closed
                .retain(|_, rec| rec.reason != BenchWindowCloseReason::UserStopped);
        }
    }

    /// 为离线待唤醒设备登记短期预开窗（设备接入并登记会话时在回 `hello` 前自动转为正式测试时间窗）。
    pub fn pre_arm(
        &self,
        device_id: &str,
        max_minutes: u32,
        wait_ttl: Duration,
    ) -> PendingBenchWindowView {
        let clamped = max_minutes.clamp(1, MAX_BENCH_WINDOW_MINUTES);
        let max_ttl = Duration::from_secs(u64::from(clamped) * 60);
        let eff_wait = wait_ttl.min(max_ttl).max(Duration::from_secs(1));
        let now = (self.now_fn)();
        let wait_expires_at = now.saturating_add(eff_wait.as_secs().max(1));
        let entry = PendingBenchWindow {
            device_id: device_id.to_owned(),
            max_minutes: clamped,
            armed_at: now,
            wait_expires_at,
            wait_deadline: Instant::now() + eff_wait,
        };
        let view = entry.to_view();
        if let Ok(mut guard) = self.inner.lock() {
            guard.pending.insert(device_id.to_owned(), entry);
        }
        view
    }

    /// 若存在针对该设备（或一次性通配 `*`）且未过期的离线预开窗，且当前未处于用户手动结束测试的阻断态，
    /// 则立即消费该预开窗并打开绑定 `(device_id, session_id)` 的正式测试时间窗。
    pub fn activate_pending(&self, device_id: &str, session_id: &str) -> Option<BenchWindowView> {
        let now = (self.now_fn)();
        let now_inst = Instant::now();
        let mut guard = self.inner.lock().ok()?;
        guard
            .pending
            .retain(|_, p| now < p.wait_expires_at && now_inst < p.wait_deadline);
        if guard.user_stopped
            || guard
                .last_closed
                .get(device_id)
                .is_some_and(|rec| rec.reason == BenchWindowCloseReason::UserStopped)
            || guard
                .last_closed
                .get("*")
                .is_some_and(|rec| rec.reason == BenchWindowCloseReason::UserStopped)
        {
            guard.pending.clear();
            return None;
        }
        let pending = guard
            .pending
            .remove(device_id)
            .or_else(|| guard.pending.remove("*"))?;
        let ttl = Duration::from_secs(u64::from(pending.max_minutes) * 60);
        let entry = BenchWindowEntry {
            device_id: device_id.to_owned(),
            session_id: session_id.to_owned(),
            opened_at: now,
            expires_at: now.saturating_add(ttl.as_secs().max(1)),
            max_minutes: pending.max_minutes,
            deadline: now_inst + ttl,
        };
        let view = entry.to_view(true);
        guard.entries.insert(device_id.to_owned(), entry);
        Some(view)
    }

    pub fn close_if_session(
        &self,
        device_id: &str,
        session_id: &str,
        reason: BenchWindowCloseReason,
    ) -> Option<BenchWindowView> {
        let now = (self.now_fn)();
        let mut guard = self.inner.lock().ok()?;
        if reason == BenchWindowCloseReason::UserStopped {
            guard.user_stopped = true;
            guard.pending.clear();
        }
        let matches = guard
            .entries
            .get(device_id)
            .is_some_and(|e| e.session_id == session_id);
        if matches {
            let entry = guard.entries.remove(device_id)?;
            guard
                .last_closed
                .insert(device_id.to_owned(), entry.to_close_record(reason, now));
            Some(entry.to_view(false))
        } else {
            None
        }
    }

    pub fn close_all(&self, reason: BenchWindowCloseReason) -> Vec<BenchWindowView> {
        let now = (self.now_fn)();
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard.pending.clear();
        let keys: Vec<String> = guard.entries.keys().cloned().collect();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(entry) = guard.entries.remove(&key) {
                guard
                    .last_closed
                    .insert(key, entry.to_close_record(reason, now));
                out.push(entry.to_view(false));
            }
        }
        out
    }

    pub fn expire_due(&self) -> Vec<BenchWindowView> {
        let now = (self.now_fn)();
        let now_inst = Instant::now();
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard
            .pending
            .retain(|_, p| now < p.wait_expires_at && now_inst < p.wait_deadline);
        let expired_keys: Vec<String> = guard
            .entries
            .iter()
            .filter_map(|(k, e)| {
                (now >= e.expires_at || now_inst >= e.deadline).then_some(k.clone())
            })
            .collect();
        let mut out = Vec::with_capacity(expired_keys.len());
        for key in expired_keys {
            if let Some(entry) = guard.entries.remove(&key) {
                guard.last_closed.insert(
                    key,
                    entry.to_close_record(BenchWindowCloseReason::Expired, now),
                );
                out.push(entry.to_view(false));
            }
        }
        out
    }

    pub fn active_for(&self, device_id: &str) -> Option<BenchWindowView> {
        let now = (self.now_fn)();
        let now_inst = Instant::now();
        let guard = self.inner.lock().ok()?;
        let entry = guard.entries.get(device_id)?;
        (now < entry.expires_at && now_inst < entry.deadline).then(|| entry.to_view(true))
    }

    pub fn active_for_session(&self, device_id: &str, session_id: &str) -> Option<BenchWindowView> {
        let now = (self.now_fn)();
        let now_inst = Instant::now();
        let guard = self.inner.lock().ok()?;
        let entry = guard.entries.get(device_id)?;
        (entry.session_id == session_id && now < entry.expires_at && now_inst < entry.deadline)
            .then(|| entry.to_view(true))
    }

    pub fn next_deadline_for_session(&self, device_id: &str, session_id: &str) -> Option<Instant> {
        let guard = self.inner.lock().ok()?;
        let entry = guard.entries.get(device_id)?;
        (entry.session_id == session_id).then_some(entry.deadline)
    }

    pub fn prune_inactive<F>(
        &self,
        mut close_reason_for_inactive: F,
    ) -> Vec<(BenchWindowView, BenchWindowCloseReason)>
    where
        F: FnMut(&str, &str) -> Option<BenchWindowCloseReason>,
    {
        let now = (self.now_fn)();
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        let stale_keys: Vec<(String, BenchWindowCloseReason)> = guard
            .entries
            .iter()
            .filter_map(|(dev, entry)| {
                close_reason_for_inactive(dev, &entry.session_id)
                    .map(|reason| (dev.clone(), reason))
            })
            .collect();
        let mut out = Vec::with_capacity(stale_keys.len());
        for (key, reason) in stale_keys {
            if let Some(entry) = guard.entries.remove(&key) {
                guard
                    .last_closed
                    .insert(key, entry.to_close_record(reason, now));
                out.push((entry.to_view(false), reason));
            }
        }
        out
    }

    pub fn list_active(&self) -> Vec<BenchWindowView> {
        let now = (self.now_fn)();
        let now_inst = Instant::now();
        self.inner
            .lock()
            .map(|guard| {
                guard
                    .entries
                    .values()
                    .filter(|e| now < e.expires_at && now_inst < e.deadline)
                    .map(|e| e.to_view(true))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn last_closed_for(&self, device_id: &str) -> Option<BenchWindowCloseRecord> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.last_closed.get(device_id).cloned())
    }

    pub fn list_last_closed(&self) -> BTreeMap<String, BenchWindowCloseRecord> {
        self.inner
            .lock()
            .map(|guard| guard.last_closed.clone())
            .unwrap_or_default()
    }
}

/// 过程记录开关控制回调（由宿主注入，负责读写 `settings.json` 的 `process_trace_enabled` 并刷新 `ProcessTrace`）。
pub trait ProcessTraceControl: Send + Sync {
    fn set_enabled(&self, enabled: bool) -> Result<ProcessTraceToggleResult, String>;
    fn flush(&self);
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessTraceToggleResult {
    pub enabled: bool,
    pub previous_enabled: bool,
    pub trace_dir_rel: String,
    pub using_custom_dir: bool,
}

/// n147 当前主合成或当前兜底合成的只读配置摘要（绝不含密钥、URL 或本机绝对路径）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DebugTtsRoleInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub provider: String,
    pub model: String,
    pub voice: String,
    pub speed: f32,
    pub speed_adjustable: bool,
}

/// n147 离线合成横评可用模型条目（只读）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DebugTtsModelEntry {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub provider: String,
    pub installed: bool,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub voice: String,
    pub speed: f32,
    pub speed_adjustable: bool,
    pub is_primary: bool,
    pub is_fallback: bool,
    pub paid: bool,
}

/// n147 `GET /debug/v1/tts/models` 响应体。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DebugTtsModelsOverview {
    pub primary: Option<DebugTtsRoleInfo>,
    pub fallback: Option<DebugTtsRoleInfo>,
    pub models: Vec<DebugTtsModelEntry>,
}

/// 通过 `DebugApiGate` 校验后签发给当前请求的令牌代次凭证（不含令牌原文）。
/// 所有需要登记取消或扣减配额的调试操作必须核对 `generation` 与当前活跃代次一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DebugAuthGrant {
    pub generation: u64,
}

/// n147 只读离线合成请求。
#[derive(Debug, Clone)]
pub struct DebugTtsSynthRequest {
    pub model_id: String,
    pub text: String,
    pub speed: Option<f32>,
    pub speaker: Option<i32>,
    /// 测付费云端合成时必须显式置 `true`，由宿主核验并预扣 1 次 24 小时配额。
    pub accept_cost: bool,
    /// 通过门禁中间件时签发的令牌代次凭证；宿主登记取消与预扣配额时必核对一致性。
    pub auth: DebugAuthGrant,
    /// HTTP 客户端断开时由路由处理器 `CancelOnDrop` 触发的取消通道发送端与接收端。
    pub cancel_tx: Option<tokio::sync::watch::Sender<bool>>,
    pub cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
}

/// n147 只读离线合成原始产出。
#[derive(Debug, Clone)]
pub struct DebugTtsSynthOutput {
    pub model_id: String,
    pub label: String,
    pub kind: String,
    pub voice: String,
    pub speed: f32,
    pub sample_rate: u32,
    pub first_chunk_ms: u64,
    pub total_ms: u64,
    pub rate_changed: bool,
    pub samples: Vec<i16>,
}

/// n147 离线合成错误（不含密钥与绝对路径）。
#[derive(Debug, Clone)]
pub struct DebugTtsBenchError {
    pub http_status: u16,
    pub code: String,
    pub message: String,
    pub failure_category: Option<String>,
    pub next_step: Option<String>,
    pub retryable: Option<bool>,
}

impl DebugTtsBenchError {
    pub fn new(http_status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            http_status,
            code: code.into(),
            message: message.into(),
            failure_category: None,
            next_step: None,
            retryable: None,
        }
    }

    pub fn with_category(mut self, category: impl Into<String>) -> Self {
        self.failure_category = Some(category.into());
        self
    }

    pub fn with_next_step(mut self, next_step: impl Into<String>, retryable: bool) -> Self {
        self.next_step = Some(next_step.into());
        self.retryable = Some(retryable);
        self
    }
}

/// n147 本机调试入口只读离线合成控制回调（由宿主注入，不改设置、不影响会话、不下发设备）。
pub trait DebugTtsBenchControl: Send + Sync {
    fn list_models(&self) -> Result<DebugTtsModelsOverview, DebugTtsBenchError>;
    fn synthesize(
        &self,
        req: DebugTtsSynthRequest,
    ) -> Result<DebugTtsSynthOutput, DebugTtsBenchError>;
    fn reset_workers(&self) {}
}

#[derive(Debug, Clone, Default)]
pub struct DebugApiAuthState {
    pub enabled: bool,
    pub expired: bool,
    /// 当前活跃调试令牌的单调递增代次（关闭或过期为 0，每次开启严格递增）。
    pub generation: u64,
    pub token: Option<String>,
    pub issued_at: u64,
    pub expires_at: u64,
}

#[derive(Default)]
struct DebugApiGateInner {
    state: DebugApiAuthState,
    on_expired: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub struct DebugApiGate {
    inner: Mutex<DebugApiGateInner>,
    next_generation: std::sync::atomic::AtomicU64,
    gen_tx: tokio::sync::watch::Sender<u64>,
    now_fn: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Default for DebugApiGate {
    fn default() -> Self {
        Self::new()
    }
}

impl DebugApiGate {
    pub fn new() -> Self {
        let (gen_tx, _) = tokio::sync::watch::channel(0);
        Self {
            inner: Mutex::new(DebugApiGateInner::default()),
            next_generation: std::sync::atomic::AtomicU64::new(0),
            gen_tx,
            now_fn: Arc::new(crate::unix_now),
        }
    }

    #[cfg(test)]
    pub fn with_clock(now_fn: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        let (gen_tx, _) = tokio::sync::watch::channel(0);
        Self {
            inner: Mutex::new(DebugApiGateInner::default()),
            next_generation: std::sync::atomic::AtomicU64::new(0),
            gen_tx,
            now_fn,
        }
    }

    /// 订阅当前调试令牌代次变化（开启/重开推送最新正代次，关闭或到期推送 `0`），
    /// 供设备会话实时感知关开关或换令牌并立即中止在途模拟轮次与数字音频喂帧。
    pub fn subscribe_generation(&self) -> tokio::sync::watch::Receiver<u64> {
        self.gen_tx.subscribe()
    }

    pub fn set_on_expired(&self, cb: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.on_expired = cb;
        }
    }

    pub fn enable(&self, token: String, issued_at: u64, expires_at: u64) -> u64 {
        let generation = self
            .next_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if let Ok(mut guard) = self.inner.lock() {
            guard.state.enabled = true;
            guard.state.expired = false;
            guard.state.generation = generation;
            guard.state.token = Some(token);
            guard.state.issued_at = issued_at;
            guard.state.expires_at = expires_at;
            let _ = self.gen_tx.send(generation);
        }
        generation
    }

    /// 原子开启新一代调试令牌并绑定属于该代的过期回调（避免跨代误触发回调）。
    pub fn enable_with_on_expired<F>(
        &self,
        token: String,
        issued_at: u64,
        expires_at: u64,
        make_cb: F,
    ) -> u64
    where
        F: FnOnce(u64) -> Arc<dyn Fn() + Send + Sync>,
    {
        let generation = self
            .next_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let cb = make_cb(generation);
        if let Ok(mut guard) = self.inner.lock() {
            guard.state.enabled = true;
            guard.state.expired = false;
            guard.state.generation = generation;
            guard.state.token = Some(token);
            guard.state.issued_at = issued_at;
            guard.state.expires_at = expires_at;
            guard.on_expired = Some(cb);
            let _ = self.gen_tx.send(generation);
        }
        generation
    }

    pub fn disable(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.state.enabled = false;
            guard.state.expired = false;
            guard.state.generation = 0;
            guard.state.token = None;
            guard.state.issued_at = 0;
            guard.state.expires_at = 0;
            guard.on_expired = None;
            let _ = self.gen_tx.send(0);
        }
    }

    pub fn snapshot(&self) -> DebugApiAuthState {
        self.inner
            .lock()
            .map(|g| g.state.clone())
            .unwrap_or_default()
    }

    /// 检查 24 小时调试令牌是否已到期；若到期则立即清掉内存状态、原子取出属于该代的过期回调并触发。
    pub fn check_expiry(&self) -> bool {
        let now = (self.now_fn)();
        let (expired, cb) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.state.enabled && guard.state.expires_at > 0 && now >= guard.state.expires_at {
                guard.state.enabled = false;
                guard.state.expired = true;
                guard.state.generation = 0;
                guard.state.token = None;
                guard.state.issued_at = 0;
                guard.state.expires_at = 0;
                let _ = self.gen_tx.send(0);
                (true, guard.on_expired.take())
            } else {
                (false, None)
            }
        };
        if let Some(cb) = cb {
            std::thread::spawn(move || cb());
        }
        expired
    }

    pub fn is_enabled_valid(&self) -> bool {
        if self.check_expiry() {
            return false;
        }
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.state.enabled && guard.state.token.is_some()
    }

    pub fn remaining_until_expiry(&self) -> Option<Duration> {
        let now = (self.now_fn)();
        let guard = self.inner.lock().ok()?;
        if !guard.state.enabled || guard.state.expires_at == 0 {
            return None;
        }
        Some(Duration::from_secs(
            guard.state.expires_at.saturating_sub(now),
        ))
    }

    #[cfg(test)]
    pub fn force_expire_for_test(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.state.expires_at = 1;
        }
    }

    /// 核对请求持有的 `DebugAuthGrant` 是否仍对应当前活跃且未过期的令牌代次。
    pub fn verify_grant(&self, grant: DebugAuthGrant) -> Result<(), (StatusCode, Value)> {
        let now = (self.now_fn)();
        let mut expired_cb = None;
        let result = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.state.enabled && guard.state.expires_at > 0 && now >= guard.state.expires_at {
                guard.state.enabled = false;
                guard.state.expired = true;
                guard.state.generation = 0;
                guard.state.token = None;
                guard.state.issued_at = 0;
                guard.state.expires_at = 0;
                let _ = self.gen_tx.send(0);
                expired_cb = guard.on_expired.take();
            }
            if guard.state.expired {
                Err((
                    StatusCode::UNAUTHORIZED,
                    json!({
                        "error": "token_expired",
                        "message": "调试令牌已满 24 小时自动作废，请在桌面主窗口重新开启"
                    }),
                ))
            } else if !guard.state.enabled || guard.state.generation == 0 {
                Err((
                    StatusCode::FORBIDDEN,
                    json!({
                        "error": "debug_disabled",
                        "message": "本机 AI 调试注入开关未开启"
                    }),
                ))
            } else if grant.generation == 0 || grant.generation != guard.state.generation {
                Err((
                    StatusCode::UNAUTHORIZED,
                    json!({
                        "error": "unauthorized",
                        "message": "当前请求使用的旧调试令牌已失效，请使用最新令牌重试"
                    }),
                ))
            } else {
                Ok(())
            }
        };
        if let Some(cb) = expired_cb {
            std::thread::spawn(move || cb());
        }
        result
    }

    /// 校验对端回环、`Host`（要求精确匹配本监听端口）、禁 `Origin`、开关未过期及常量时间 Bearer 令牌。
    /// 校验通过返回绑定本次令牌代次的 [`DebugAuthGrant`]。
    pub fn verify_for_port(
        &self,
        headers: &HeaderMap,
        peer: SocketAddr,
        expected_port: u16,
    ) -> Result<DebugAuthGrant, (StatusCode, Value)> {
        if !peer.ip().is_loopback() {
            return Err((
                StatusCode::FORBIDDEN,
                json!({
                    "error": "loopback_only",
                    "message": "调试入口仅允许本机 127.0.0.1 访问"
                }),
            ));
        }
        let host_values: Vec<_> = headers.get_all(axum::http::header::HOST).iter().collect();
        if host_values.len() != 1 {
            return Err((
                StatusCode::FORBIDDEN,
                json!({
                    "error": "host_not_allowed",
                    "message": "调试入口仅接受匹配本端口的回环 Host 请求"
                }),
            ));
        }
        let valid_host = host_values[0]
            .to_str()
            .ok()
            .is_some_and(|raw| is_allowed_loopback_host_for_port(raw, expected_port));
        if !valid_host {
            return Err((
                StatusCode::FORBIDDEN,
                json!({
                    "error": "host_not_allowed",
                    "message": "调试入口仅接受匹配本端口的回环 Host 请求"
                }),
            ));
        }
        if headers.contains_key(axum::http::header::ORIGIN) {
            return Err((
                StatusCode::FORBIDDEN,
                json!({
                    "error": "origin_not_allowed",
                    "message": "调试入口拒绝浏览器跨源访问"
                }),
            ));
        }
        let now = (self.now_fn)();
        let (expected_token, generation) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.state.expired {
                return Err((
                    StatusCode::UNAUTHORIZED,
                    json!({
                        "error": "token_expired",
                        "message": "调试令牌已满 24 小时自动作废，请在桌面主窗口重新开启"
                    }),
                ));
            }
            if !guard.state.enabled || guard.state.token.is_none() || guard.state.generation == 0 {
                return Err((
                    StatusCode::FORBIDDEN,
                    json!({
                        "error": "debug_disabled",
                        "message": "本机 AI 调试注入开关未开启"
                    }),
                ));
            }
            if guard.state.expires_at > 0 && now >= guard.state.expires_at {
                guard.state.enabled = false;
                guard.state.expired = true;
                guard.state.generation = 0;
                guard.state.token = None;
                guard.state.issued_at = 0;
                guard.state.expires_at = 0;
                let _ = self.gen_tx.send(0);
                let cb = guard.on_expired.take();
                drop(guard);
                if let Some(cb) = cb {
                    std::thread::spawn(move || cb());
                }
                return Err((
                    StatusCode::UNAUTHORIZED,
                    json!({
                        "error": "token_expired",
                        "message": "调试令牌已满 24 小时自动作废，请在桌面主窗口重新开启"
                    }),
                ));
            }
            (
                guard.state.token.clone().unwrap_or_default(),
                guard.state.generation,
            )
        };
        let provided = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                let mut parts = v.splitn(2, ' ');
                let scheme = parts.next()?.trim();
                let token = parts.next()?.trim();
                (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
            });
        let Some(provided) = provided else {
            return Err((
                StatusCode::UNAUTHORIZED,
                json!({
                    "error": "unauthorized",
                    "message": "缺少调试令牌（Authorization: Bearer <token>）"
                }),
            ));
        };
        if !constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
            return Err((
                StatusCode::UNAUTHORIZED,
                json!({
                    "error": "unauthorized",
                    "message": "调试令牌无效"
                }),
            ));
        }
        Ok(DebugAuthGrant { generation })
    }
}

/// 严格校验 `Host` 请求头同时满足回环主机名白名单且端口精确匹配当前监听端口 `expected_port`。
pub fn is_allowed_loopback_host_for_port(raw_host: &str, expected_port: u16) -> bool {
    let trimmed = raw_host.trim();
    if !moss_ai_protocol::ssrf::is_allowed_strict_loopback_host_header(trimmed) {
        return false;
    }
    let parsed_port: Option<u16> = if trimmed.starts_with('[') {
        let Some(end) = trimmed.find(']') else {
            return false;
        };
        let rest = &trimmed[end + 1..];
        if rest.is_empty() {
            None
        } else {
            let Some(port_str) = rest.strip_prefix(':') else {
                return false;
            };
            port_str.parse::<u16>().ok()
        }
    } else if let Some((_, port_str)) = trimmed.split_once(':') {
        port_str.parse::<u16>().ok()
    } else {
        None
    };
    match parsed_port {
        Some(port) => port == expected_port,
        None => expected_port == 80,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub const DEBUG_JSON_BODY_LIMIT: usize = 64 * 1024;
const DEBUG_AUDIO_BODY_LIMIT: usize = 2_400_000;
const DEBUG_MAX_CONCURRENT_REQUESTS: usize = 16;
const MAX_BENCH_TTS_TEXT_CHARS: usize = 500;
const MAX_BENCH_TTS_PCM_BYTES: usize = 4 * 1024 * 1024;

/// n146 未推送自定义唤醒词时的默认官方唤醒词。
pub const DEFAULT_WAKE_WORD: &str = "你好小智";

/// 供宿主动态挂载语音调试路由的运行中语音服务句柄（零拷贝共享 `Arc<Shared>`）。
#[derive(Clone)]
pub struct VoiceDebugHandle {
    pub(crate) shared: Arc<Shared>,
}

/// 宿主按请求实时查询当前运行中语音服务的回调；语音未启动时返回 `None`，对应语音路由返回 503。
pub type VoiceHandleProvider = Arc<dyn Fn() -> Option<VoiceDebugHandle> + Send + Sync>;

#[derive(Clone)]
struct VoiceDebugRouteState {
    voice: VoiceHandleProvider,
}

#[derive(Clone)]
struct VerifiedDebugContext {
    gate: Arc<DebugApiGate>,
    grant: DebugAuthGrant,
}

impl VerifiedDebugContext {
    /// 读完请求体后紧贴执行动作前再次核对令牌代次有效，阻断上传正文途中关开关/重开/过期竞态。
    fn verify_still_valid(&self) -> Result<(), Response> {
        self.gate
            .verify_grant(self.grant)
            .map_err(|(status, body)| json_error(status, body))
    }
}

async fn debug_auth_and_limit_middleware(
    State((gate, limit, expected_port)): State<(
        Arc<DebugApiGate>,
        Arc<tokio::sync::Semaphore>,
        u16,
    )>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Response {
    let grant = match gate.verify_for_port(req.headers(), peer, expected_port) {
        Ok(grant) => grant,
        Err((status, body)) => return json_error(status, body),
    };
    let Ok(_permit) = limit.try_acquire_owned() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "too_many_requests",
                "message": "调试入口并发请求过多，请稍后重试"
            }),
        );
    };
    req.extensions_mut().insert(grant);
    req.extensions_mut().insert(VerifiedDebugContext {
        gate: gate.clone(),
        grant,
    });
    next.run(req).await
}

/// 给宿主组装好的调试路由统一套上回环 + 精确端口 Host + 禁 Origin + 常量时间 Bearer 令牌 + 并发上限中间件。
pub fn wrap_debug_router(router: Router, gate: Arc<DebugApiGate>, expected_port: u16) -> Router {
    let mw_state = (
        gate,
        Arc::new(tokio::sync::Semaphore::new(DEBUG_MAX_CONCURRENT_REQUESTS)),
        expected_port,
    );
    router.layer(middleware::from_fn_with_state(
        mw_state,
        debug_auth_and_limit_middleware,
    ))
}

/// 语音服务交出供宿主挂载的受限调试路由（不含监听与鉴权中间件，由宿主统一门禁）。
/// 语音服务未启动时统一返回 503 `voice_service_not_running` + `next_step`。
pub fn voice_routes(voice: VoiceHandleProvider) -> Router {
    let state = VoiceDebugRouteState { voice };
    let audio_route = Router::new()
        .route(
            "/debug/v1/devices/{device_id}/inject-audio",
            post(inject_audio),
        )
        .layer(DefaultBodyLimit::max(DEBUG_AUDIO_BODY_LIMIT));
    Router::new()
        .route("/debug/v1/devices", get(list_devices))
        .route(
            "/debug/v1/devices/{device_id}/turns",
            get(list_device_turns),
        )
        .route("/debug/v1/devices/{device_id}/inject", post(inject_text))
        .route("/debug/v1/bench-window", post(control_bench_window))
        .route("/debug/v1/turns/{turn_id}", get(get_turn_detail))
        .route("/debug/v1/process-trace", post(toggle_process_trace))
        .route("/debug/v1/tts/models", get(list_tts_models))
        .route("/debug/v1/tts/synthesize", post(synthesize_tts_bench))
        .layer(DefaultBodyLimit::max(DEBUG_JSON_BODY_LIMIT))
        .merge(audio_route)
        .with_state(state)
}

/// 严格绑定 `127.0.0.1`，绝不监听 `0.0.0.0` 或局域网地址。
pub fn bind_loopback_listener(preferred_port: u16) -> Result<(std::net::TcpListener, u16), String> {
    let bind_one = |port: u16| -> Result<(std::net::TcpListener, u16), std::io::Error> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = std::net::TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let actual = listener.local_addr()?.port();
        Ok((listener, actual))
    };
    match bind_one(preferred_port) {
        Ok(pair) => Ok(pair),
        Err(_) if preferred_port != 0 => {
            bind_one(0).map_err(|e| format!("绑定本机调试端口 127.0.0.1 失败：{e}"))
        }
        Err(e) => Err(format!("绑定本机调试端口 127.0.0.1 失败：{e}")),
    }
}

fn json_error(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn voice_service_not_running_response() -> Response {
    json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "error": "voice_service_not_running",
            "message": "内置语音服务未运行",
            "next_step": "请在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务。",
            "retryable": true,
        }),
    )
}

fn tts_bench_error_response(err: DebugTtsBenchError) -> Response {
    let status = StatusCode::from_u16(err.http_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut body = json!({
        "error": err.code,
        "message": err.message,
        "failure_category": err.failure_category,
    });
    if let Some(map) = body.as_object_mut() {
        if let Some(next_step) = err.next_step {
            map.insert("next_step".into(), Value::String(next_step));
        }
        if let Some(retryable) = err.retryable {
            map.insert("retryable".into(), Value::Bool(retryable));
        }
    }
    json_error(status, body)
}

fn normalize_wake_word_or_default(raw: String) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        DEFAULT_WAKE_WORD.to_owned()
    } else {
        trimmed.to_owned()
    }
}

async fn list_devices(State(state): State<VoiceDebugRouteState>) -> Response {
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let shared = handle.shared;
    let sessions = shared.active_device_sessions();
    let bench_windows = shared.bench_windows.list_active();
    let bench_window_last_closed = shared.bench_windows.list_last_closed();
    let active_laser_job = match shared.config.active_laser_job.clone() {
        Some(probe) => tokio::task::spawn_blocking(move || probe())
            .await
            .unwrap_or(true),
        None => false,
    };
    let device_ids: Vec<String> = sessions.iter().map(|s| s.device_id.clone()).collect();
    let (default_wake_word, per_device_wake_words) =
        match shared.config.wake_word_for_device.clone() {
            Some(probe) => tokio::task::spawn_blocking(move || {
                let global = normalize_wake_word_or_default(probe(None));
                let per_dev: BTreeMap<String, String> = device_ids
                    .into_iter()
                    .map(|id| {
                        let word = normalize_wake_word_or_default(probe(Some(&id)));
                        (id, word)
                    })
                    .collect();
                (global, per_dev)
            })
            .await
            .unwrap_or_else(|_| (DEFAULT_WAKE_WORD.to_owned(), BTreeMap::new())),
            None => (DEFAULT_WAKE_WORD.to_owned(), BTreeMap::new()),
        };
    let devices: Vec<Value> = sessions
        .into_iter()
        .map(|s| {
            let latest_turn_id =
                (s.latest_turn > 0).then(|| format!("{}:{}", s.session_id, s.latest_turn));
            let wake_word = per_device_wake_words
                .get(&s.device_id)
                .cloned()
                .unwrap_or_else(|| default_wake_word.clone());
            let last_closed = bench_window_last_closed.get(&s.device_id);
            json!({
                "device_id": s.device_id,
                "session_id": s.session_id,
                "state": s.state,
                "level": s.level,
                "recent_peak_level": s.recent_peak_level,
                "latest_turn": s.latest_turn,
                "latest_turn_id": latest_turn_id,
                "bench_window": s.bench_window,
                "bench_window_last_closed": last_closed,
                "transport": s.transport,
                "audio_channel_open": s.audio_channel_open,
                "wake_word": wake_word,
                "connected_at": s.connected_at,
                "device_mcp_enabled": s.device_mcp_enabled,
                "device_tools_ready": s.device_tools_ready,
                "device_tools_count": s.device_tools.len(),
                "device_tools": s.device_tools,
                "screen_monochrome": s.screen_monochrome,
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "mode": shared.config.mode,
            "active_laser_job": active_laser_job,
            "wake_word": default_wake_word,
            "bench_windows": bench_windows,
            "bench_window_last_closed": bench_window_last_closed,
            "devices": devices,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct DeviceTurnsQuery {
    #[serde(default)]
    limit: Option<usize>,
}

async fn list_device_turns(
    State(state): State<VoiceDebugRouteState>,
    Path(device_id): Path<String>,
    Query(query): Query<DeviceTurnsQuery>,
) -> Response {
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let shared = handle.shared;
    shared.sync_bench_windows();
    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let turns = shared.state.turn_details_for_device(&device_id, limit);
    (
        StatusCode::OK,
        Json(json!({
            "device_id": device_id,
            "turns": turns,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct BenchWindowBody {
    device_id: String,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    open: Option<bool>,
    #[serde(default)]
    max_minutes: Option<u32>,
    #[serde(default)]
    allow_offline: bool,
}

async fn control_bench_window(
    State(state): State<VoiceDebugRouteState>,
    axum::Extension(auth_ctx): axum::Extension<VerifiedDebugContext>,
    Json(body): Json<BenchWindowBody>,
) -> Response {
    if let Err(resp) = auth_ctx.verify_still_valid() {
        return resp;
    }
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let shared = handle.shared;
    let device_id = body.device_id.trim();
    if device_id.is_empty() || device_id.len() > 128 {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_device_id",
                "message": "device_id 不能为空"
            }),
        );
    }
    let is_open = match (body.action.as_deref().map(str::trim), body.open) {
        (Some("open"), _) => true,
        (Some("close"), _) => false,
        (None, Some(flag)) => flag,
        _ => {
            return json_error(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_action",
                    "message": "bench_window 的 action 只能是 open 或 close"
                }),
            );
        }
    };
    if is_open {
        let max_minutes = body.max_minutes.unwrap_or(DEFAULT_BENCH_WINDOW_MINUTES);
        if max_minutes == 0 || max_minutes > MAX_BENCH_WINDOW_MINUTES {
            return json_error(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_max_minutes",
                    "message": format!("max_minutes 须为 1 ~ {MAX_BENCH_WINDOW_MINUTES} 分钟")
                }),
            );
        }
        match shared.open_bench_window_with_options(device_id, max_minutes, body.allow_offline) {
            Ok(BenchWindowOpenOutcome::Active(view)) => (
                StatusCode::OK,
                Json(json!({
                    "device_id": device_id,
                    "action": "open",
                    "pending": false,
                    "bench_window": view,
                })),
            )
                .into_response(),
            Ok(BenchWindowOpenOutcome::Pending(pending)) => (
                StatusCode::OK,
                Json(json!({
                    "device_id": device_id,
                    "action": "open",
                    "pending": true,
                    "bench_window": Value::Null,
                    "max_minutes": pending.max_minutes,
                    "wait_expires_at": pending.wait_expires_at,
                })),
            )
                .into_response(),
            Err(err) => {
                let status = StatusCode::from_u16(err.http_status)
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                json_error(
                    status,
                    json!({
                        "error": err.code,
                        "message": err.message,
                    }),
                )
            }
        }
    } else {
        let closed = shared.close_bench_window(
            device_id,
            BenchWindowCloseReason::ScriptClosed,
            "脚本主动关闭",
        );
        (
            StatusCode::OK,
            Json(json!({
                "device_id": device_id,
                "action": "close",
                "closed": closed,
                "bench_window": Value::Null,
            })),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
struct InjectAudioBody {
    pcm_base64: String,
    #[serde(default)]
    sample_rate: Option<u32>,
    #[serde(default)]
    frame_ms: Option<u32>,
    #[serde(default)]
    lead_silence_ms: Option<u32>,
    #[serde(default)]
    tail_silence_ms: Option<u32>,
}

async fn inject_audio(
    State(state): State<VoiceDebugRouteState>,
    Path(device_id): Path<String>,
    axum::Extension(auth_ctx): axum::Extension<VerifiedDebugContext>,
    Json(body): Json<InjectAudioBody>,
) -> Response {
    if let Err(resp) = auth_ctx.verify_still_valid() {
        return resp;
    }
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let shared = handle.shared;
    if !shared.is_bench_window_active(&device_id) {
        return json_error(
            StatusCode::FORBIDDEN,
            json!({
                "error": "bench_window_required",
                "message": "数字音频注入仅允许在已打开的测试时间窗内使用"
            }),
        );
    }
    let sample_rate = body.sample_rate.unwrap_or(16_000);
    if !matches!(sample_rate, 16_000 | 24_000) {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_sample_rate",
                "message": "数字音频注入采样率仅支持 16000 或 24000 Hz"
            }),
        );
    }
    let frame_ms = body.frame_ms.unwrap_or(60);
    if !matches!(frame_ms, 20 | 40 | 60) {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_frame_ms",
                "message": "frame_ms 仅支持 20、40 或 60"
            }),
        );
    }
    let lead_silence_ms = body.lead_silence_ms.unwrap_or(180).min(1_000);
    let tail_silence_ms = body.tail_silence_ms.unwrap_or(600).clamp(200, 2_000);
    let max_bytes = (sample_rate as usize) * 2 * MAX_INJECT_AUDIO_SECS;
    let raw_bytes = match decode_base64(&body.pcm_base64, max_bytes) {
        Ok(bytes) => bytes,
        Err(message) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_audio",
                    "message": message,
                }),
            );
        }
    };
    if raw_bytes.is_empty() || raw_bytes.len() % 2 != 0 {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_audio",
                "message": "pcm_base64 须为非空且字节数为偶数的 16 位有符号小端 PCM"
            }),
        );
    }
    let pcm: Vec<i16> = raw_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    if let Err(resp) = auth_ctx.verify_still_valid() {
        return resp;
    }
    match shared
        .inject_audio_async(
            &device_id,
            pcm,
            sample_rate,
            frame_ms,
            lead_silence_ms,
            tail_silence_ms,
            Some(auth_ctx.grant),
        )
        .await
    {
        Ok(ack) => (StatusCode::ACCEPTED, Json(ack)).into_response(),
        Err(err) => {
            let status =
                StatusCode::from_u16(err.http_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            json_error(
                status,
                json!({
                    "error": err.code,
                    "message": err.message,
                }),
            )
        }
    }
}

fn decode_base64(input: &str, max_decoded_bytes: usize) -> Result<Vec<u8>, String> {
    let mut cleaned = Vec::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        cleaned.push(byte);
    }
    if cleaned.is_empty() || cleaned.len() % 4 != 0 {
        return Err("pcm_base64 编码长度无效".into());
    }
    let estimated = (cleaned.len() / 4) * 3;
    if estimated > max_decoded_bytes + 3 {
        return Err(format!("数字音频超出最长 {MAX_INJECT_AUDIO_SECS} 秒上限"));
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(estimated);
    let last_chunk_idx = cleaned.len() / 4 - 1;
    for (idx, chunk) in cleaned.as_chunks::<4>().0.iter().enumerate() {
        let a = val(chunk[0]).ok_or_else(|| "pcm_base64 包含非法字符".to_owned())?;
        let b = val(chunk[1]).ok_or_else(|| "pcm_base64 包含非法字符".to_owned())?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        if (pad2 || pad3) && idx != last_chunk_idx {
            return Err("pcm_base64 填充位置非法".into());
        }
        if pad2 && !pad3 {
            return Err("pcm_base64 填充格式非法".into());
        }
        out.push((a << 2) | (b >> 4));
        if !pad2 {
            let c = val(chunk[2]).ok_or_else(|| "pcm_base64 包含非法字符".to_owned())?;
            out.push((b << 4) | (c >> 2));
            if !pad3 {
                let d = val(chunk[3]).ok_or_else(|| "pcm_base64 包含非法字符".to_owned())?;
                out.push((c << 6) | d);
            }
        }
        if out.len() > max_decoded_bytes {
            return Err(format!("数字音频超出最长 {MAX_INJECT_AUDIO_SECS} 秒上限"));
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
struct InjectBody {
    text: String,
}

async fn inject_text(
    State(state): State<VoiceDebugRouteState>,
    Path(device_id): Path<String>,
    axum::Extension(auth_ctx): axum::Extension<VerifiedDebugContext>,
    Json(body): Json<InjectBody>,
) -> Response {
    if let Err(resp) = auth_ctx.verify_still_valid() {
        return resp;
    }
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    // 本机调试入口注入的轮次强制 simulated = true，并把令牌代次送入设备队列在开轮前再次核验。
    match handle
        .shared
        .inject_text_async(&device_id, body.text, true, Some(auth_ctx.grant))
        .await
    {
        Ok(ack) => (StatusCode::ACCEPTED, Json(ack)).into_response(),
        Err(err) => {
            let status =
                StatusCode::from_u16(err.http_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            json_error(
                status,
                json!({
                    "error": err.code,
                    "message": err.message,
                }),
            )
        }
    }
}

async fn get_turn_detail(
    State(state): State<VoiceDebugRouteState>,
    Path(turn_id): Path<String>,
) -> Response {
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let shared = handle.shared;
    let Some(detail) = shared.state.turn_detail(&turn_id) else {
        return json_error(
            StatusCode::NOT_FOUND,
            json!({
                "error": "turn_not_found",
                "message": "找不到该轮次的联调明细"
            }),
        );
    };
    let session = shared.state.session_by_id(&detail.session_id);
    let mut value = serde_json::to_value(&detail).unwrap_or_else(|_| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.insert("device_online".into(), Value::Bool(session.is_some()));
        map.insert(
            "device_state".into(),
            session
                .as_ref()
                .map(|s| Value::String(s.state.clone()))
                .unwrap_or_else(|| Value::String("offline".into())),
        );
        map.insert(
            "device_level".into(),
            Value::from(session.as_ref().map_or(0, |s| s.level)),
        );
    }
    (StatusCode::OK, Json(value)).into_response()
}

#[derive(Deserialize)]
struct ProcessTraceBody {
    enabled: bool,
    #[serde(default)]
    flush: Option<bool>,
}

async fn toggle_process_trace(
    State(state): State<VoiceDebugRouteState>,
    axum::Extension(auth_ctx): axum::Extension<VerifiedDebugContext>,
    Json(body): Json<ProcessTraceBody>,
) -> Response {
    if let Err(resp) = auth_ctx.verify_still_valid() {
        return resp;
    }
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let Some(control) = handle.shared.config.debug_process_trace.clone() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "process_trace_unavailable",
                "message": "过程记录控制未挂载"
            }),
        );
    };
    let should_flush = body.flush.unwrap_or(!body.enabled);
    let enabled = body.enabled;
    let outcome = tokio::task::spawn_blocking(move || {
        if should_flush {
            control.flush();
        }
        let result = control.set_enabled(enabled)?;
        if should_flush {
            control.flush();
        }
        Ok::<_, String>(result)
    })
    .await;
    match outcome {
        Ok(Ok(result)) => (StatusCode::OK, Json(result)).into_response(),
        Ok(Err(message)) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "error": "process_trace_failed",
                "message": message,
            }),
        ),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "error": "process_trace_failed",
                "message": "过程记录切换任务异常中断",
            }),
        ),
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

async fn list_tts_models(State(state): State<VoiceDebugRouteState>) -> Response {
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let Some(control) = handle.shared.config.debug_tts_bench.clone() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "tts_bench_unavailable",
                "message": "离线合成测评接口未挂载"
            }),
        );
    };
    let outcome = tokio::task::spawn_blocking(move || control.list_models()).await;
    match outcome {
        Ok(Ok(overview)) => (StatusCode::OK, Json(overview)).into_response(),
        Ok(Err(err)) => tts_bench_error_response(err),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "error": "tts_bench_failed",
                "message": "读取合成模型清单任务异常中断",
            }),
        ),
    }
}

#[derive(Deserialize)]
struct DebugTtsSynthBody {
    model_id: String,
    text: String,
    #[serde(default)]
    speed: Option<f32>,
    #[serde(default)]
    speaker: Option<i32>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    accept_cost: bool,
}

struct CancelOnDrop(tokio::sync::watch::Sender<bool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

async fn synthesize_tts_bench(
    State(state): State<VoiceDebugRouteState>,
    axum::Extension(auth): axum::Extension<DebugAuthGrant>,
    Json(body): Json<DebugTtsSynthBody>,
) -> Response {
    let Some(handle) = (state.voice)() else {
        return voice_service_not_running_response();
    };
    let Some(control) = handle.shared.config.debug_tts_bench.clone() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "tts_bench_unavailable",
                "message": "离线合成测评接口未挂载"
            }),
        );
    };
    let model_id = body.model_id.trim();
    if model_id.is_empty()
        || model_id.len() > 64
        || !model_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        || model_id.contains("..")
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_model_id",
                "message": "model_id 格式无效"
            }),
        );
    }
    let text = body.text.trim();
    if text.is_empty() || text.chars().count() > MAX_BENCH_TTS_TEXT_CHARS {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_text",
                "message": format!("合成文字不能为空且不超过 {MAX_BENCH_TTS_TEXT_CHARS} 字")
            }),
        );
    }
    if let Some(speed) = body.speed
        && (!speed.is_finite() || !(0.5..=2.0).contains(&speed))
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_speed",
                "message": "speed 须在 0.5 ~ 2.0 之间"
            }),
        );
    }
    let format = body.format.as_deref().map(str::trim).unwrap_or("wav");
    if !matches!(format, "wav" | "pcm") {
        return json_error(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_format",
                "message": "format 仅支持 wav 或 pcm"
            }),
        );
    }
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());
    let req = DebugTtsSynthRequest {
        model_id: model_id.to_owned(),
        text: text.to_owned(),
        speed: body.speed,
        speaker: body.speaker,
        accept_cost: body.accept_cost,
        auth,
        cancel_tx: Some(cancel_tx),
        cancel_rx: Some(cancel_rx),
    };
    let format_owned = format.to_owned();
    let outcome = tokio::task::spawn_blocking(move || control.synthesize(req)).await;
    match outcome {
        Ok(Ok(out)) => {
            if out.sample_rate == 0 || out.samples.is_empty() {
                return json_error(
                    StatusCode::BAD_GATEWAY,
                    json!({
                        "error": "empty_audio",
                        "message": "合成未返回有效音频样本"
                    }),
                );
            }
            if out.samples.len().saturating_mul(2) > MAX_BENCH_TTS_PCM_BYTES {
                return json_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({
                        "error": "audio_too_large",
                        "message": "合成音频超过单次只读接口返回上限"
                    }),
                );
            }
            let duration_ms =
                (out.samples.len() as u64).saturating_mul(1000) / u64::from(out.sample_rate).max(1);
            let raw_bytes = if format_owned == "pcm" {
                let mut buf = Vec::with_capacity(out.samples.len() * 2);
                for s in &out.samples {
                    buf.extend_from_slice(&s.to_le_bytes());
                }
                buf
            } else {
                moss_voice_providers::wav::encode_wav(&out.samples, out.sample_rate)
            };
            (
                StatusCode::OK,
                Json(json!({
                    "model_id": out.model_id,
                    "label": out.label,
                    "kind": out.kind,
                    "voice": out.voice,
                    "speed": out.speed,
                    "sample_rate": out.sample_rate,
                    "channels": 1,
                    "format": format_owned,
                    "first_chunk_ms": out.first_chunk_ms,
                    "total_ms": out.total_ms,
                    "duration_ms": duration_ms,
                    "rate_changed": out.rate_changed,
                    "audio_base64": encode_base64(&raw_bytes),
                })),
            )
                .into_response()
        }
        Ok(Err(err)) => tts_bench_error_response(err),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "error": "tts_bench_failed",
                "message": "离线合成任务异常中断",
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn dummy_headers(token: Option<&str>, origin: Option<&str>, host: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(host) = host {
            h.insert(axum::http::header::HOST, host.parse().unwrap());
        }
        if let Some(t) = token {
            h.insert(
                axum::http::header::AUTHORIZATION,
                format!("Bearer {t}").parse().unwrap(),
            );
        }
        if let Some(o) = origin {
            h.insert(axum::http::header::ORIGIN, o.parse().unwrap());
        }
        h
    }

    #[test]
    fn gate_enforces_loopback_origin_switch_token_and_24h_ttl() {
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let c = clock.clone();
        let gate = DebugApiGate::with_clock(Arc::new(move || c.load(Ordering::Acquire)));
        let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51234);
        let lan = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)), 51234);
        let port = DEFAULT_DEBUG_PORT;
        let ok_default_host = Some("127.0.0.1:18009");

        // 开关关闭时拒绝
        let err = gate
            .verify_for_port(
                &dummy_headers(Some("tok"), None, ok_default_host),
                loopback,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert_eq!(err.1["error"], "debug_disabled");

        // 开启后：非回环地址拒绝
        gate.enable(
            "secret-token-123".into(),
            1_000_000,
            1_000_000 + DEBUG_TOKEN_TTL_SECS,
        );
        let err = gate
            .verify_for_port(
                &dummy_headers(Some("secret-token-123"), None, ok_default_host),
                lan,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert_eq!(err.1["error"], "loopback_only");

        // 缺少 Host 或重复 Host 拒绝
        let err = gate
            .verify_for_port(
                &dummy_headers(Some("secret-token-123"), None, None),
                loopback,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert_eq!(err.1["error"], "host_not_allowed");

        let mut dup_host = dummy_headers(Some("secret-token-123"), None, ok_default_host);
        dup_host.append(axum::http::header::HOST, "localhost:18009".parse().unwrap());
        let err = gate.verify_for_port(&dup_host, loopback, port).unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert_eq!(err.1["error"], "host_not_allowed");

        // 带浏览器 Origin 拒绝
        let err = gate
            .verify_for_port(
                &dummy_headers(
                    Some("secret-token-123"),
                    Some("http://localhost:5173"),
                    ok_default_host,
                ),
                loopback,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        assert_eq!(err.1["error"], "origin_not_allowed");

        // 缺少或错误令牌拒绝
        let err = gate
            .verify_for_port(&dummy_headers(None, None, ok_default_host), loopback, port)
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);
        let err = gate
            .verify_for_port(
                &dummy_headers(Some("wrong-token"), None, ok_default_host),
                loopback,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);

        // 非回环、畸形或端口不精确匹配的 Host（含 DNS 重绑定、省略端口、错端口）均拒绝
        for rejected_host in [
            "evil.example:18009",
            "[localhost]:18009",
            "[127.0.0.1]:18009",
            "localhost:99999",
            "::1",
            "127.0.0.1",
            "localhost",
            "[::1]",
            "127.0.0.1:9666",
            "localhost:18010",
            "[::1]:18010",
        ] {
            let bad_host = dummy_headers(Some("secret-token-123"), None, Some(rejected_host));
            let err = gate.verify_for_port(&bad_host, loopback, port).unwrap_err();
            assert_eq!(err.0, StatusCode::FORBIDDEN, "应拒绝 Host {rejected_host}");
            assert_eq!(err.1["error"], "host_not_allowed");
        }

        // 仅精确匹配当前监听端口的回环 Host 放行
        for ok_host in ["127.0.0.1:18009", "localhost:18009", "[::1]:18009"] {
            let h = dummy_headers(Some("secret-token-123"), None, Some(ok_host));
            assert!(
                gate.verify_for_port(&h, loopback, port).is_ok(),
                "应放行回环 Host {ok_host}"
            );
        }

        // 满 24 小时后自动作废
        clock.store(1_000_000 + DEBUG_TOKEN_TTL_SECS, Ordering::Release);
        let err = gate
            .verify_for_port(
                &dummy_headers(Some("secret-token-123"), None, ok_default_host),
                loopback,
                port,
            )
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);
        assert_eq!(err.1["error"], "token_expired");
        assert!(!gate.snapshot().enabled, "过期后应立即清掉内存开关状态");
    }

    #[test]
    fn bench_window_store_and_base64_decoder_enforce_bounds() {
        let clock = Arc::new(AtomicU64::new(10_000));
        let c = clock.clone();
        let store = BenchWindowStore::with_clock(Arc::new(move || c.load(Ordering::Acquire)));

        let view = store.open("dev-1", "sess-1", 30);
        assert!(view.active);
        assert_eq!(view.max_minutes, 30);
        assert_eq!(view.expires_at, 10_000 + 30 * 60);
        assert!(store.active_for("dev-1").is_some());

        // 不同 session_id 不能误关当前会话的窗口，且 active_for_session 严格隔离会话
        assert!(
            store
                .close_if_session(
                    "dev-1",
                    "sess-other",
                    BenchWindowCloseReason::DeviceDisconnected
                )
                .is_none()
        );
        assert!(store.last_closed_for("dev-1").is_none());
        assert!(store.active_for("dev-1").is_some());
        assert!(store.active_for_session("dev-1", "sess-1").is_some());
        assert!(store.active_for_session("dev-1", "sess-other").is_none());

        // 到达最长时长后自动到期清理并记录原因 expired
        clock.store(10_000 + 30 * 60, Ordering::Release);
        assert!(store.active_for("dev-1").is_none());
        let expired = store.expire_due();
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].device_id, "dev-1");
        assert!(store.list_active().is_empty());
        let last = store.last_closed_for("dev-1").expect("应记录到期关窗");
        assert_eq!(last.session_id, "sess-1");
        assert_eq!(last.reason, BenchWindowCloseReason::Expired);
        assert_eq!(last.closed_at, 10_000 + 30 * 60);

        // 用户手动结束后，后续同一会话断开的 close_if_session 不得覆盖 user_stopped
        clock.store(20_000, Ordering::Release);
        store.open("dev-1", "sess-2", 15);
        clock.store(20_120, Ordering::Release);
        assert!(
            store
                .close("dev-1", BenchWindowCloseReason::UserStopped)
                .is_some()
        );
        assert!(
            store
                .close_if_session(
                    "dev-1",
                    "sess-2",
                    BenchWindowCloseReason::DeviceDisconnected
                )
                .is_none()
        );
        let last_user = store.last_closed_for("dev-1").unwrap();
        assert_eq!(last_user.session_id, "sess-2");
        assert_eq!(last_user.reason, BenchWindowCloseReason::UserStopped);
        assert_eq!(last_user.closed_at, 20_120);

        // 各关窗路径：script_closed / device_disconnected / debug_disabled / token_expired / device_revoked
        clock.store(21_000, Ordering::Release);
        store.open("dev-1", "sess-3", 10);
        assert!(
            store
                .close("dev-1", BenchWindowCloseReason::ScriptClosed)
                .is_some()
        );
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::ScriptClosed
        );

        store.open("dev-1", "sess-4", 10);
        assert!(
            store
                .close_if_session(
                    "dev-1",
                    "sess-4",
                    BenchWindowCloseReason::DeviceDisconnected
                )
                .is_some()
        );
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::DeviceDisconnected
        );

        store.open("dev-1", "sess-5", 10);
        let pruned = store.prune_inactive(|_, _| Some(BenchWindowCloseReason::DeviceRevoked));
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].1, BenchWindowCloseReason::DeviceRevoked);
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::DeviceRevoked
        );

        store.open("dev-1", "sess-6", 10);
        assert_eq!(
            store.close_all(BenchWindowCloseReason::DebugDisabled).len(),
            1
        );
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::DebugDisabled
        );

        store.open("dev-1", "sess-7", 10);
        assert_eq!(
            store.close_all(BenchWindowCloseReason::TokenExpired).len(),
            1
        );
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::TokenExpired
        );

        // rollback_if_session 撤销未生效窗口时不得覆盖前一次关窗原因
        store.open("dev-1", "sess-8", 10);
        assert!(store.rollback_if_session("dev-1", "sess-8"));
        assert_eq!(
            store.last_closed_for("dev-1").unwrap().reason,
            BenchWindowCloseReason::TokenExpired
        );
        assert_eq!(store.last_closed_for("dev-1").unwrap().session_id, "sess-7");

        // 任一设备点击“立即结束测试”（UserStopped）后，进入全局 user_stopped 状态：
        // 此前预挂的通配 `*` 立即清理，后续无论重开 `*` 还是另一台设备 `dev-2` 均被阻断，直到桌面 clear_user_stopped
        let _ = store.pre_arm("*", 10, Duration::from_secs(60));
        let _ =
            store.close_with_session("dev-1", Some("sess-9"), BenchWindowCloseReason::UserStopped);
        assert!(store.is_user_stopped("dev-1"));
        assert!(store.is_user_stopped("*"));
        assert!(store.is_user_stopped("dev-2"));
        assert!(store.activate_pending("dev-2", "sess-10").is_none());
        let _ = store.pre_arm("*", 10, Duration::from_secs(60));
        assert!(store.activate_pending("dev-1", "sess-11").is_none());
        let _ = store.pre_arm("*", 10, Duration::from_secs(60));
        assert!(
            store.activate_pending("dev-2", "sess-12").is_none(),
            "结束 dev-1 后即使存在通配 * 预置，dev-2 也不能接上"
        );
        store.clear_user_stopped();
        assert!(!store.is_user_stopped("dev-1"));
        assert!(!store.is_user_stopped("*"));
        assert!(!store.is_user_stopped("dev-2"));
        let _ = store.pre_arm("*", 10, Duration::from_secs(60));
        assert_eq!(
            store
                .activate_pending("dev-2", "sess-13")
                .unwrap()
                .device_id,
            "dev-2"
        );

        // base64 编解码校验：正常填充、非法字符、超长拦截与往返一致
        assert_eq!(decode_base64("AAECAw==", 16).unwrap(), vec![0, 1, 2, 3]);
        assert_eq!(decode_base64("AQID", 16).unwrap(), vec![1, 2, 3]);
        assert!(decode_base64("!!!", 16).is_err());
        assert!(decode_base64("AAECAw==", 2).is_err());
        assert_eq!(encode_base64(&[]), "");
        for sample in [
            vec![0x00],
            vec![0x01, 0x02],
            vec![0x01, 0x02, 0x03],
            vec![0x52, 0x49, 0x46, 0x46, 0xff, 0xfe, 0x80, 0x7f],
        ] {
            let encoded = encode_base64(&sample);
            let decoded = decode_base64(&encoded, 64).unwrap();
            assert_eq!(decoded, sample, "encode_base64/decode_base64 必须可逆");
        }
    }
}
