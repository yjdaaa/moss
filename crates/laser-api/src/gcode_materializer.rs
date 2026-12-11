//! 交互预览可选后台异步 `.gcode` 物化引擎（仅在请求显式 `defer_gcode=true` 时启用，默认关闭）。
//!
//! 设计不变量：
//! - 有界懒启动后台池（2 线程，队列上限 16；满队时同步内联回落，不丢任务、不无限堆内存）；
//! - 同一 `source_key` 新预览到达或显式 `cancel` 时置位 `AtomicBool` 取消旧未完成物化，零残留 `.tmp`/`.gcode` 孤儿文件；
//! - 落盘严格经同目录临时文件 → 显式关闭句柄 → 原子改名（Windows 兼容）→ `ring` 硬件 SHA-256 →
//!   在 `record_transition_guard_for(&workflow_id)` 下原子回写冻结 `gcode_sha256` 与 `confirmation_snapshot`；
//! - 发送、严格模式审批、走边框、对位预览与 `/preview` 下载全部经 `ensure_gcode_materialized` 阻塞等待冻结，
//!   再照常重读物理文件重算 SHA-256 与执行全部既有安全门禁。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use laser_core::gcode::DeferredRasterGcode;

use crate::files::write_file_atomic;
use crate::guardian::GuardianWake;
use crate::http::failure;
use crate::twin_bundle_cache::TwinBundleCache;
use crate::workflow::record_transition_guard_for;

const WORKER_COUNT: usize = 2;
const MAX_QUEUE_LEN: usize = 16;
const MAX_RETAINED_TERMINAL_SLOTS: usize = 256;
const WAIT_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct PendingGcodeJob {
    pub(crate) deferred: DeferredRasterGcode,
    pub(crate) gcode_path: PathBuf,
    pub(crate) gcode_file: String,
    pub(crate) source_key: String,
    pub(crate) material: String,
    pub(crate) thickness_mm: f64,
    pub(crate) air_assist_notice: Option<String>,
    pub(crate) air_assist: Option<serde_json::Value>,
    pub(crate) is_draw: bool,
}

#[derive(Clone)]
pub(crate) struct MaterializeStoreTarget {
    pub(crate) store: Option<Arc<dyn laser_runtime::RuntimeStore + Send + Sync>>,
    pub(crate) workflows: Arc<Mutex<BTreeMap<String, serde_json::Value>>>,
    pub(crate) twin_bundle_cache: Arc<TwinBundleCache>,
    pub(crate) twin_event_wake: Arc<GuardianWake>,
    pub(crate) shutdown_requested: Arc<AtomicBool>,
}

enum SlotState {
    Pending,
    Committing,
    Ready,
    Cancelled(String),
    Failed(String),
}

impl SlotState {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Ready | Self::Cancelled(_) | Self::Failed(_))
    }
}

pub(crate) struct MaterializationSlot {
    workflow_id: String,
    gcode_file: String,
    cancel: Arc<AtomicBool>,
    cancel_reason: Mutex<Option<String>>,
    state: Mutex<SlotState>,
    cv: Condvar,
    finished_seq: AtomicU64,
}

impl MaterializationSlot {
    fn new(workflow_id: String, gcode_file: String) -> Self {
        Self {
            workflow_id,
            gcode_file,
            cancel: Arc::new(AtomicBool::new(false)),
            cancel_reason: Mutex::new(None),
            state: Mutex::new(SlotState::Pending),
            cv: Condvar::new(),
            finished_seq: AtomicU64::new(0),
        }
    }

    fn request_cancel(&self, reason: &str) {
        if let Ok(mut guard) = self.cancel_reason.lock()
            && guard.is_none()
        {
            *guard = Some(reason.to_owned());
        }
        self.cancel.store(true, Ordering::Release);
    }

    fn resolved_cancel_reason(&self) -> String {
        self.cancel_reason
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "该预览已取消或被新预览取代，请重新生成预览".to_owned())
    }

    fn finish(&self, next: SlotState, seq: u64) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = next;
        self.finished_seq.store(seq, Ordering::Release);
        self.cv.notify_all();
    }
}

struct MaterializeTask {
    slot: Arc<MaterializationSlot>,
    job: PendingGcodeJob,
    target: MaterializeStoreTarget,
}

struct MaterializerQueue {
    pending: VecDeque<MaterializeTask>,
    shutdown: bool,
    active_workers: usize,
}

#[derive(Default)]
struct SlotRegistry {
    by_workflow: HashMap<String, Arc<MaterializationSlot>>,
    by_file: HashMap<String, Arc<MaterializationSlot>>,
    by_source_latest: HashMap<String, String>,
}

impl SlotRegistry {
    fn prune_terminal_slots(&mut self) {
        let mut terminal: Vec<(u64, String, String)> = self
            .by_workflow
            .values()
            .filter_map(|slot| {
                let seq = slot.finished_seq.load(Ordering::Acquire);
                if seq > 0 {
                    Some((seq, slot.workflow_id.clone(), slot.gcode_file.clone()))
                } else {
                    None
                }
            })
            .collect();
        if terminal.len() <= MAX_RETAINED_TERMINAL_SLOTS {
            return;
        }
        terminal.sort_by_key(|(seq, _, _)| *seq);
        let remove_count = terminal.len() - MAX_RETAINED_TERMINAL_SLOTS;
        for (_, wf_id, file) in terminal.into_iter().take(remove_count) {
            self.by_workflow.remove(&wf_id);
            self.by_file.remove(&file);
        }
        self.by_source_latest
            .retain(|_, wf_id| self.by_workflow.contains_key(wf_id));
    }
}

struct MaterializerShared {
    queue: Mutex<MaterializerQueue>,
    queue_cv: Condvar,
    slots: RwLock<SlotRegistry>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    finish_seq: AtomicU64,
}

pub(crate) struct GcodeMaterializer {
    shared: Arc<MaterializerShared>,
}

impl Default for GcodeMaterializer {
    fn default() -> Self {
        Self::new()
    }
}

impl GcodeMaterializer {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(MaterializerShared {
                queue: Mutex::new(MaterializerQueue {
                    pending: VecDeque::new(),
                    shutdown: false,
                    active_workers: 0,
                }),
                queue_cv: Condvar::new(),
                slots: RwLock::new(SlotRegistry::default()),
                workers: Mutex::new(Vec::new()),
                finish_seq: AtomicU64::new(1),
            }),
        }
    }

    /// 严格按 `workers -> queue` 锁序懒启动后台工作线程，杜绝与 `shutdown()` 并发产生孤儿线程，
    /// 且记录真实存活线程数 `active_workers`（若 OS 线程耗尽导致 `active_workers == 0`，由 `enqueue_reserved` 自动内联回落）。
    fn ensure_workers_started(&self) {
        let mut handles = self
            .shared
            .workers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.shutdown || queue.active_workers >= WORKER_COUNT {
            return;
        }
        let missing = WORKER_COUNT - queue.active_workers;
        for idx in 0..missing {
            let shared = Arc::clone(&self.shared);
            let builder = std::thread::Builder::new().name(format!("moss-gcode-mat-{idx}"));
            if let Ok(handle) = builder.spawn(move || worker_loop(shared)) {
                queue.active_workers += 1;
                handles.push(handle);
            } else {
                break;
            }
        }
    }

    /// 阶段 1（在 `store.put` 之前调用）：先占位登记 `(workflow_id, gcode_file)` 到 `SlotRegistry`，
    /// 消除“记录已落库但槽位尚未登记”的 TOCTOU 窗口；此时尚未取代同源旧预览，确保 `store.put` 失败时不误杀旧预览。
    pub(crate) fn reserve_slot(
        &self,
        workflow_id: String,
        gcode_file: String,
    ) -> Arc<MaterializationSlot> {
        let slot = Arc::new(MaterializationSlot::new(
            workflow_id.clone(),
            gcode_file.clone(),
        ));
        let mut reg = self
            .shared
            .slots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reg.prune_terminal_slots();
        reg.by_workflow.insert(workflow_id, Arc::clone(&slot));
        reg.by_file.insert(gcode_file, Arc::clone(&slot));
        slot
    }

    /// 若 `store.put` 失败，撤销阶段 1 预占槽位并清理待冻结孪生缓存，唤醒任何等待者。
    pub(crate) fn abort_reserved(
        &self,
        slot: &Arc<MaterializationSlot>,
        twin_bundle_cache: &TwinBundleCache,
    ) {
        let reason = "预览保存失败，后台刀路物化已撤销";
        slot.request_cancel(reason);
        twin_bundle_cache.remove_pending(&slot.gcode_file);
        {
            let mut reg = self
                .shared
                .slots
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reg.by_workflow.remove(&slot.workflow_id);
            reg.by_file.remove(&slot.gcode_file);
            reg.by_source_latest
                .retain(|_, wf_id| wf_id != &slot.workflow_id);
        }
        let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
        slot.finish(SlotState::Cancelled(reason.to_owned()), seq);
    }

    /// 阶段 2（在 `store.put` 成功后调用）：投递预占槽位到有界队列异步物化；
    /// - 若服务已进入 `shutdown`，立刻取消并清理 pending 缓存（绝不在停机期回落内联写盘）；
    /// - 仅在未停机且（无存活工作线程 或 队列已满）时同步内联回落，防止永久挂起。
    pub(crate) fn enqueue_reserved(
        &self,
        slot: Arc<MaterializationSlot>,
        job: PendingGcodeJob,
        target: MaterializeStoreTarget,
    ) {
        if slot.cancel.load(Ordering::Acquire) || target.shutdown_requested.load(Ordering::Acquire)
        {
            target.twin_bundle_cache.remove_pending(&job.gcode_file);
            let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
            slot.finish(SlotState::Cancelled(slot.resolved_cancel_reason()), seq);
            return;
        }
        if !job.source_key.is_empty() {
            let superseded_slot = {
                let mut reg = self
                    .shared
                    .slots
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                reg.by_source_latest
                    .insert(job.source_key.clone(), slot.workflow_id.clone())
                    .filter(|prev_id| prev_id != &slot.workflow_id)
                    .and_then(|prev_id| reg.by_workflow.get(&prev_id).cloned())
            };
            if let Some(prev) = superseded_slot {
                let reason = "该预览已被新预览取代，未落盘刀路，请使用最新预览或重新生成";
                prev.request_cancel(reason);
                target.twin_bundle_cache.remove_pending(&prev.gcode_file);
                self.evict_queued_task(&prev.workflow_id, reason);
            }
        }
        self.ensure_workers_started();

        let task = MaterializeTask {
            slot: Arc::clone(&slot),
            job,
            target,
        };

        enum Dispatch {
            Queued,
            ShutdownCancel(MaterializeTask),
            InlineFallback(MaterializeTask),
        }

        let decision = {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queue.shutdown {
                Dispatch::ShutdownCancel(task)
            } else if queue.active_workers == 0 || queue.pending.len() >= MAX_QUEUE_LEN {
                Dispatch::InlineFallback(task)
            } else {
                queue.pending.push_back(task);
                self.shared.queue_cv.notify_one();
                Dispatch::Queued
            }
        };

        match decision {
            Dispatch::Queued => {}
            Dispatch::ShutdownCancel(task) => {
                task.target
                    .twin_bundle_cache
                    .remove_pending(&task.job.gcode_file);
                let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
                task.slot
                    .finish(SlotState::Cancelled("服务正在关闭，刀路未落盘".into()), seq);
            }
            Dispatch::InlineFallback(task) => {
                run_materialize_task(&self.shared, task);
            }
        }
    }

    /// 从等待队列中立刻摘除已被取消的任务并唤醒等待者，避免快速连续调参占满有界队列。
    fn evict_queued_task(&self, workflow_id: &str, reason: &str) {
        let evicted = {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(pos) = queue
                .pending
                .iter()
                .position(|t| t.slot.workflow_id == workflow_id)
            {
                queue.pending.remove(pos)
            } else {
                None
            }
        };
        if let Some(task) = evicted {
            let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
            task.slot
                .finish(SlotState::Cancelled(reason.to_owned()), seq);
        }
    }

    /// 取消指定 `workflow_id` 的在途后台物化；若已取消或已入队，立即置位取消并清理挂起的孪生缓存。
    pub(crate) fn cancel_workflow(&self, workflow_id: &str, twin_bundle_cache: &TwinBundleCache) {
        let slot = self
            .shared
            .slots
            .read()
            .ok()
            .and_then(|reg| reg.by_workflow.get(workflow_id).cloned());
        if let Some(slot) = slot {
            let reason = "该 workflow 已取消，刀路未落盘";
            slot.request_cancel(reason);
            twin_bundle_cache.remove_pending(&slot.gcode_file);
            self.evict_queued_task(workflow_id, reason);
        }
    }

    /// 阻塞等待指定 `workflow_id` 的延迟 `.gcode` 物化完成并冻结 `gcode_sha256`（非延迟任务立即返回 `Ok(())`）。
    pub(crate) fn ensure_workflow_ready(
        &self,
        workflow_id: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        let slot = self
            .shared
            .slots
            .read()
            .ok()
            .and_then(|reg| reg.by_workflow.get(workflow_id).cloned());
        let Some(slot) = slot else {
            return Ok(());
        };
        wait_for_slot(&slot)
    }

    /// 按 `.gcode` 文件名阻塞等待延迟物化完成（供 `/preview?path=*.gcode` 与 `&download=1` 使用）。
    pub(crate) fn ensure_file_ready(&self, filename: &str) -> Result<(), (u16, serde_json::Value)> {
        let slot = self
            .shared
            .slots
            .read()
            .ok()
            .and_then(|reg| reg.by_file.get(filename).cloned());
        let Some(slot) = slot else {
            return Ok(());
        };
        wait_for_slot(&slot)
    }

    /// 停机清理：按 `workers -> queue` 严格锁序置停机并摘取全部线程句柄，取消未开始任务并 join 等待退出。
    pub(crate) fn shutdown(&self) {
        let (handles, drained_tasks) = {
            let mut workers = self
                .shared
                .workers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let drained: Vec<MaterializeTask> = {
                let mut queue = self
                    .shared
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                queue.shutdown = true;
                let mut out = Vec::with_capacity(queue.pending.len());
                while let Some(task) = queue.pending.pop_front() {
                    out.push(task);
                }
                self.shared.queue_cv.notify_all();
                out
            };
            (std::mem::take(&mut *workers), drained)
        };
        for task in drained_tasks {
            task.slot.request_cancel("服务正在关闭，刀路未落盘");
            task.target
                .twin_bundle_cache
                .remove_pending(&task.job.gcode_file);
            let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
            task.slot
                .finish(SlotState::Cancelled("服务正在关闭，刀路未落盘".into()), seq);
        }
        if let Ok(reg) = self.shared.slots.read() {
            for slot in reg.by_workflow.values() {
                slot.request_cancel("服务正在关闭，刀路未落盘");
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
    }
}

fn wait_for_slot(slot: &MaterializationSlot) -> Result<(), (u16, serde_json::Value)> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    let mut guard = slot
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        match &*guard {
            SlotState::Ready => return Ok(()),
            SlotState::Cancelled(reason) => {
                return Err((
                    409,
                    failure(
                        reason.clone(),
                        Some(
                            serde_json::json!({ "error_code": "gcode_materialization_cancelled" }),
                        ),
                    ),
                ));
            }
            SlotState::Failed(reason) => {
                return Err((
                    500,
                    failure(
                        format!("后台生成刀路文件失败：{reason}"),
                        Some(serde_json::json!({ "error_code": "gcode_materialization_failed" })),
                    ),
                ));
            }
            SlotState::Pending | SlotState::Committing => {
                let now = Instant::now();
                if now >= deadline {
                    return Err((
                        504,
                        failure(
                            "等待后台刀路文件落盘超时，请稍后重试或重新生成预览",
                            Some(
                                serde_json::json!({ "error_code": "gcode_materialization_timeout" }),
                            ),
                        ),
                    ));
                }
                let remaining = deadline.saturating_duration_since(now);
                let (next, _) = slot
                    .cv
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard = next;
            }
        }
    }
}

struct WorkerExitGuard {
    shared: Arc<MaterializerShared>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.active_workers = queue.active_workers.saturating_sub(1);
    }
}

fn worker_loop(shared: Arc<MaterializerShared>) {
    let _exit_guard = WorkerExitGuard {
        shared: Arc::clone(&shared),
    };
    loop {
        let task = {
            let mut queue = shared
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(task) = queue.pending.pop_front() {
                    break Some(task);
                }
                if queue.shutdown {
                    break None;
                }
                queue = shared
                    .queue_cv
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let Some(task) = task else {
            break;
        };
        run_materialize_task(&shared, task);
    }
}

fn run_materialize_task(shared: &MaterializerShared, task: MaterializeTask) {
    let MaterializeTask { slot, job, target } = task;
    let next_seq = || shared.finish_seq.fetch_add(1, Ordering::Relaxed);

    if slot.cancel.load(Ordering::Acquire) || target.shutdown_requested.load(Ordering::Acquire) {
        target.twin_bundle_cache.remove_pending(&job.gcode_file);
        slot.finish(
            SlotState::Cancelled(slot.resolved_cancel_reason()),
            next_seq(),
        );
        return;
    }

    // 1. 持无锁并行序列化完整 G-code 字节流（每行响应 cancel 原子标志即时中断）
    let Some(bytes) = job.deferred.materialize_gcode_bytes(&slot.cancel) else {
        target.twin_bundle_cache.remove_pending(&job.gcode_file);
        slot.finish(
            SlotState::Cancelled(slot.resolved_cancel_reason()),
            next_seq(),
        );
        return;
    };

    if slot.cancel.load(Ordering::Acquire) || target.shutdown_requested.load(Ordering::Acquire) {
        target.twin_bundle_cache.remove_pending(&job.gcode_file);
        slot.finish(
            SlotState::Cancelled(slot.resolved_cancel_reason()),
            next_seq(),
        );
        return;
    }

    // 2. 使用工作区 ring 硬件加速计算完整物理 SHA-256 与行数
    let gcode_sha = crate::sha256_hex(&bytes);
    let gcode_bytes_len = bytes.len();
    let gcode_lines = job.deferred.total_lines;

    // 3. 在提交门禁前最后一次检查取消标志，通过后进入不可取消的 Committing 态
    {
        let mut guard = slot
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.cancel.load(Ordering::Acquire)
            || target.shutdown_requested.load(Ordering::Acquire)
            || guard.is_terminal()
        {
            drop(guard);
            target.twin_bundle_cache.remove_pending(&job.gcode_file);
            slot.finish(
                SlotState::Cancelled(slot.resolved_cancel_reason()),
                next_seq(),
            );
            return;
        }
        *guard = SlotState::Committing;
    }

    // 4. 临时文件 + 关闭句柄 + 原子改名落盘（兼容 Windows 替换语义）
    if let Err(err) = write_file_atomic(&job.gcode_path, &bytes) {
        target.twin_bundle_cache.remove_pending(&job.gcode_file);
        slot.finish(SlotState::Failed(err), next_seq());
        return;
    }

    // 5. 在单 workflow_id 分片锁下原子回写冻结 gcode_sha256 与 confirmation_snapshot；
    //    若提交期间该 workflow 已被 cancel，则删除刚落盘的文件（零孤儿文件）
    let commit_result = {
        let _transition = record_transition_guard_for(&slot.workflow_id);
        commit_frozen_gcode_to_store(
            &target,
            &slot.workflow_id,
            &job,
            &gcode_sha,
            gcode_bytes_len,
            gcode_lines,
        )
    };

    match commit_result {
        Ok(CommitOutcome::Frozen) => {
            target
                .twin_bundle_cache
                .promote_pending(&job.gcode_file, gcode_sha, true);
            target.twin_event_wake.notify();
            slot.finish(SlotState::Ready, next_seq());
        }
        Ok(CommitOutcome::WorkflowCancelledOrMissing) => {
            let _ = std::fs::remove_file(&job.gcode_path);
            target.twin_bundle_cache.remove_pending(&job.gcode_file);
            slot.finish(
                SlotState::Cancelled("该 workflow 已取消，刀路文件已清理".into()),
                next_seq(),
            );
        }
        Err(err) => {
            let _ = std::fs::remove_file(&job.gcode_path);
            target.twin_bundle_cache.remove_pending(&job.gcode_file);
            slot.finish(SlotState::Failed(err), next_seq());
        }
    }
}

enum CommitOutcome {
    Frozen,
    WorkflowCancelledOrMissing,
}

fn commit_frozen_gcode_to_store(
    target: &MaterializeStoreTarget,
    workflow_id: &str,
    job: &PendingGcodeJob,
    gcode_sha: &str,
    gcode_bytes_len: usize,
    gcode_lines: usize,
) -> Result<CommitOutcome, String> {
    let apply = |payload: &mut serde_json::Value| -> CommitOutcome {
        let status = payload.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if status == "cancelled" {
            return CommitOutcome::WorkflowCancelledOrMissing;
        }
        let Some(root) = payload.as_object_mut() else {
            return CommitOutcome::WorkflowCancelledOrMissing;
        };
        if let Some(artifacts) = root
            .get_mut("artifacts")
            .and_then(serde_json::Value::as_object_mut)
        {
            artifacts.insert(
                "gcode_sha256".into(),
                serde_json::Value::String(gcode_sha.to_owned()),
            );
            artifacts.insert("gcode_bytes".into(), serde_json::json!(gcode_bytes_len));
            artifacts.insert("gcode_lines".into(), serde_json::json!(gcode_lines));
            artifacts.insert("gcode_materializing".into(), serde_json::json!(false));
        }
        let mut snapshot = serde_json::json!({
            "gcode_file": job.gcode_file,
            "gcode_sha256": gcode_sha,
            "material": job.material,
            "thickness_mm": job.thickness_mm,
        });
        if job.is_draw
            && let Some(map) = snapshot.as_object_mut()
        {
            map.insert(
                "air_assist".into(),
                job.air_assist.clone().unwrap_or(serde_json::Value::Null),
            );
        }
        if let (Some(notice), Some(map)) =
            (job.air_assist_notice.as_ref(), snapshot.as_object_mut())
        {
            map.insert("air_assist_notice".into(), serde_json::json!(notice));
        }
        root.insert("confirmation_snapshot".into(), snapshot);
        root.insert(
            "updated_at".into(),
            serde_json::json!(crate::unix_seconds()),
        );
        CommitOutcome::Frozen
    };

    if let Some(store) = target.store.as_deref() {
        let Some(mut stored) = store
            .get(laser_runtime::RecordKind::Workflow, workflow_id)
            .map_err(|e| format!("读取 workflow 失败: {e:?}"))?
        else {
            return Ok(CommitOutcome::WorkflowCancelledOrMissing);
        };
        if stored.status.as_deref() == Some("cancelled") {
            return Ok(CommitOutcome::WorkflowCancelledOrMissing);
        }
        match apply(&mut stored.payload) {
            CommitOutcome::WorkflowCancelledOrMissing => {
                return Ok(CommitOutcome::WorkflowCancelledOrMissing);
            }
            CommitOutcome::Frozen => {
                store
                    .put(&stored)
                    .map_err(|e| format!("写回冻结 SHA-256 失败: {e:?}"))?;
                return Ok(CommitOutcome::Frozen);
            }
        }
    }

    let mut map = target
        .workflows
        .lock()
        .map_err(|_| "内存工作流锁异常".to_string())?;
    let Some(payload) = map.get_mut(workflow_id) else {
        return Ok(CommitOutcome::WorkflowCancelledOrMissing);
    };
    Ok(apply(payload))
}
