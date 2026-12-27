//! 慢 AI 通道有界许可池与可取消任务登记表（docs/developer/safety/ai-providers.md §4.14，断言 A10 / A12 核心）。
//!
//! 五条硬约束：
//! 1. 按操作类型拆分独立非阻塞有界许可（`draw_ai_image = 1`、`draw_ai_text = 2`、`provider_admin_probe = 2`），
//!    满额立即拒绝，零无界队列；
//! 2. `SlowPermit` 由真正执行 I/O 的异步任务持有，**仅在任务完全退出 `Drop` 时释放**，严禁取消时提前清锁放行第二个付费请求；
//! 3. `POST /api/draw/ai-cancel` 绑定 `(caller_identity, request_id, task_generation)`：
//!    - 跨调用方取消返 `403 ai_cancel_forbidden`；
//!    - 先取消后登记命中短期有界墓碑（上限 64、TTL 60 秒），任务登记时立即中止且 0 次外发；
//!    - 重复取消幂等返 200；
//!    - 旧任务迟到取消绝不影响新启动任务（断言 A10）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use laser_contracts::CallerContext;

pub(crate) const DRAW_AI_IMAGE_MAX: usize = 1;
pub(crate) const DRAW_AI_TEXT_MAX: usize = 2;
pub(crate) const PROVIDER_ADMIN_PROBE_MAX: usize = 2;

const MAX_TOMBSTONES: usize = 64;
const TOMBSTONE_TTL: Duration = Duration::from_secs(60);

/// 非阻塞有界并发许可池（满额立即返回 `None`，零排队）。
#[derive(Debug)]
pub(crate) struct SlowPermitPool {
    in_flight: Arc<AtomicUsize>,
    limit: usize,
}

impl SlowPermitPool {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            in_flight: Arc::new(AtomicUsize::new(0)),
            limit,
        }
    }

    pub(crate) fn try_acquire(&self) -> Option<SlowPermit> {
        let mut current = self.in_flight.load(Ordering::Acquire);
        loop {
            if current >= self.limit {
                return None;
            }
            match self.in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(SlowPermit(Arc::clone(&self.in_flight))),
                Err(actual) => current = actual,
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn active_count(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }
}

/// RAII 慢任务许可：仅在持有该许可的异步任务彻底退出时释放。
#[derive(Debug)]
pub(crate) struct SlowPermit(Arc<AtomicUsize>);

impl Drop for SlowPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 生成不可预测的默认 `request_id`。
pub(crate) fn generate_request_id() -> String {
    let mut bytes = [0u8; 12];
    if getrandom::fill(&mut bytes).is_ok() {
        format!("req_{}", hex::encode(bytes))
    } else {
        static FALLBACK_SEQ: AtomicU64 = AtomicU64::new(1);
        format!("req_seq_{}", FALLBACK_SEQ.fetch_add(1, Ordering::Relaxed))
    }
}

/// 从已认证的 `CallerContext` 派生确定性调用方身份键，防止跨调用方恶意取消他人任务。
pub(crate) fn caller_identity_key(ctx: &CallerContext) -> String {
    match ctx {
        CallerContext::Desktop => "desktop".into(),
        CallerContext::Loopback => "loopback".into(),
        CallerContext::Lan { pairing_id } => format!("lan:{pairing_id}"),
        CallerContext::Voice {
            device_id,
            session_id,
        } => format!("voice:{device_id}:{session_id}"),
        CallerContext::McpBridge => "mcp".into(),
        CallerContext::Gateway { session_id } => format!("gateway:{session_id}"),
        CallerContext::Approval { approval_id } => format!("approval:{approval_id}"),
    }
}

struct ActiveTaskEntry {
    caller_key: String,
    task_generation: u64,
    cancel_tx: tokio::sync::watch::Sender<bool>,
    cancelled: bool,
}

#[derive(Default)]
struct TaskRegistryInner {
    active: HashMap<String, ActiveTaskEntry>,
    /// 先取消后登记墓碑表：`request_id -> (caller_key, recorded_at)`
    pending_cancels: HashMap<String, (String, Instant)>,
    /// 近期已完成/已取消记录表（供重复取消幂等返 200 且仍保持调用方隔离）
    completed: HashMap<String, (String, Instant)>,
}

impl TaskRegistryInner {
    fn prune_expired(&mut self, now: Instant) {
        self.pending_cancels
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < TOMBSTONE_TTL);
        self.completed
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < TOMBSTONE_TTL);
    }

    fn insert_bounded(
        map: &mut HashMap<String, (String, Instant)>,
        key: String,
        owner: String,
        now: Instant,
    ) {
        if map.len() >= MAX_TOMBSTONES
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(key, (owner, now));
    }
}

pub(crate) struct AiTaskRegistry {
    next_generation: AtomicU64,
    inner: Mutex<TaskRegistryInner>,
}

impl Default for AiTaskRegistry {
    fn default() -> Self {
        Self {
            next_generation: AtomicU64::new(1),
            inner: Mutex::new(TaskRegistryInner::default()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RegisterTaskError {
    PreCancelled,
    DuplicateActiveRequestId,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CancelTaskOutcome {
    Accepted { task_generation: u64 },
    AcceptedPending,
    AlreadyCancelled,
    AlreadyFinished,
    StaleGeneration,
    Forbidden,
}

/// 已登记的在途 AI 任务句柄；`Drop` 时自动注销并记录完成墓碑。
pub(crate) struct RegisteredAiTask {
    registry: Arc<AiTaskRegistry>,
    pub(crate) request_id: String,
    caller_key: String,
    pub(crate) task_generation: u64,
    pub(crate) cancel_rx: tokio::sync::watch::Receiver<bool>,
}

impl Drop for RegisteredAiTask {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.registry.inner.lock() {
            let matches_gen = inner
                .active
                .get(&self.request_id)
                .is_some_and(|e| e.task_generation == self.task_generation);
            if matches_gen {
                inner.active.remove(&self.request_id);
                let now = Instant::now();
                inner.prune_expired(now);
                TaskRegistryInner::insert_bounded(
                    &mut inner.completed,
                    self.request_id.clone(),
                    self.caller_key.clone(),
                    now,
                );
            }
        }
    }
}

impl AiTaskRegistry {
    pub(crate) fn register(
        self: &Arc<Self>,
        caller_key: String,
        request_id: String,
    ) -> Result<RegisteredAiTask, RegisterTaskError> {
        let now = Instant::now();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.prune_expired(now);

        // 先取消后登记：若同调用方已对同一 request_id 提交过取消墓碑，直接消费墓碑并中止（0 次上游请求）
        if let Some((owner, _)) = inner.pending_cancels.get(&request_id)
            && *owner == caller_key
        {
            inner.pending_cancels.remove(&request_id);
            TaskRegistryInner::insert_bounded(&mut inner.completed, request_id, caller_key, now);
            return Err(RegisterTaskError::PreCancelled);
        }

        if inner.active.contains_key(&request_id) {
            return Err(RegisterTaskError::DuplicateActiveRequestId);
        }

        let task_generation = self.next_generation.fetch_add(1, Ordering::AcqRel);
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        inner.active.insert(
            request_id.clone(),
            ActiveTaskEntry {
                caller_key: caller_key.clone(),
                task_generation,
                cancel_tx,
                cancelled: false,
            },
        );

        Ok(RegisteredAiTask {
            registry: Arc::clone(self),
            request_id,
            caller_key,
            task_generation,
            cancel_rx,
        })
    }

    pub(crate) fn cancel(
        &self,
        caller_key: &str,
        request_id: &str,
        expected_generation: Option<u64>,
    ) -> CancelTaskOutcome {
        let now = Instant::now();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.prune_expired(now);

        if let Some(entry) = inner.active.get_mut(request_id) {
            if entry.caller_key != caller_key {
                return CancelTaskOutcome::Forbidden;
            }
            if expected_generation.is_some_and(|g| g != entry.task_generation) {
                return CancelTaskOutcome::StaleGeneration;
            }
            if entry.cancelled {
                return CancelTaskOutcome::AlreadyCancelled;
            }
            entry.cancelled = true;
            let _ = entry.cancel_tx.send(true);
            return CancelTaskOutcome::Accepted {
                task_generation: entry.task_generation,
            };
        }

        if let Some((owner, _)) = inner.completed.get(request_id) {
            if owner != caller_key {
                return CancelTaskOutcome::Forbidden;
            }
            return CancelTaskOutcome::AlreadyFinished;
        }

        // 若携带了旧任务的显式 task_generation 且未命中当前活动任务，则按迟到取消直接忽略（断言 A10）
        if expected_generation.is_some() {
            return CancelTaskOutcome::StaleGeneration;
        }

        // 尚未登记的任务写入短期取消墓碑（若另一调用方已写同 ID 墓碑，不覆盖）
        if let Some((owner, _)) = inner.pending_cancels.get(request_id) {
            if owner != caller_key {
                return CancelTaskOutcome::Forbidden;
            }
            return CancelTaskOutcome::AcceptedPending;
        }
        TaskRegistryInner::insert_bounded(
            &mut inner.pending_cancels,
            request_id.to_owned(),
            caller_key.to_owned(),
            now,
        );
        CancelTaskOutcome::AcceptedPending
    }

    /// 停机或服务销毁时立即唤醒所有在途异步任务退出。
    pub(crate) fn cancel_all(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            for entry in inner.active.values_mut() {
                entry.cancelled = true;
                let _ = entry.cancel_tx.send(true);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn active_generation(&self, request_id: &str) -> Option<u64> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.active.get(request_id).map(|e| e.task_generation))
    }
}
