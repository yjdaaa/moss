//! 交互预览可选后台异步 `.gcode` 物化引擎（仅在请求显式 `defer_gcode=true` 时启用，默认关闭）。
//!
//! 设计不变量：
//! - 有界懒启动后台池（2 线程，队列上限 16 项且排队扫描线 IR 估算合计不超过 [`MAX_QUEUED_IR_BYTES`]；
//!   满队或超预算时同步内联回落，不丢任务、不无限堆内存）；
//! - 同一取代键（发起方 + 目标机器 + 素材，见 `source_key`）按生成先后（`generation_seq`）新取代旧：
//!   较新的预览到达或显式 `cancel` 时置位 `AtomicBool` 取消旧未完成物化，生成较早却后入队的预览不会反杀较新的预览；
//!   零残留 `.tmp`/`.gcode` 孤儿文件；
//! - 落盘严格经同目录临时文件 → 显式关闭句柄 → 原子改名（Windows 兼容）→ `ring` 硬件 SHA-256 →
//!   在 `record_transition_guard_for(&workflow_id)` 下原子回写冻结 `gcode_sha256` 与 `confirmation_snapshot`；
//! - 发送、严格模式审批、走边框、对位预览与 `/preview` 下载全部经 `ensure_gcode_materialized` 阻塞等待冻结，
//!   再照常重读物理文件重算 SHA-256 与执行全部既有安全门禁。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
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
/// 排队中（尚未被工作线程取走）的扫描线 IR 估算内存合计上限：超出时新任务改在请求线程同步落盘。
/// 单项不受此限（队列为空时照常入队），与同步路径单次生成占用的内存同级。
const MAX_QUEUED_IR_BYTES: usize = 128 * 1024 * 1024;
/// 每行 G-code 对应的扫描线 IR 内存上界估算：每段 `(f64, f64, i32)` 24 B 至少产出 1 行、
/// 每条扫描行约 64 B 至少产出 2 行，另留 `Vec` 扩容余量；回退路径整份文本每行也在此量级内。
const ESTIMATED_IR_BYTES_PER_LINE: usize = 48;

pub(crate) struct PendingGcodeJob {
    pub(crate) deferred: DeferredRasterGcode,
    pub(crate) gcode_path: PathBuf,
    pub(crate) gcode_file: String,
    /// 取代键：同一键内新预览取代旧预览。生成函数只填素材部分，路由再补上发起方与目标机器作用域。
    pub(crate) source_key: String,
    /// 生成开始时领取的序号（[`GcodeMaterializer::next_generation_seq`]）；0 表示未领取，入队时补领。
    pub(crate) generation_seq: u64,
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
    /// 落盘并冻结后的 G-code SHA-256（`Ready` 之前写入），供过程记录按冻结值校验复制附件。
    frozen_sha256: OnceLock<String>,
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
            frozen_sha256: OnceLock::new(),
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

    #[cfg(test)]
    pub(crate) fn finish_ready_for_test(&self) {
        self.finish(SlotState::Ready, 1);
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
    /// 入队时的 IR 内存估算，出队时从 `pending_bytes` 扣回。
    queued_bytes: usize,
}

struct MaterializerQueue {
    pending: VecDeque<MaterializeTask>,
    /// 排队任务的 IR 估算内存合计。
    pending_bytes: usize,
    shutdown: bool,
    active_workers: usize,
}

impl MaterializerQueue {
    fn take_at(&mut self, index: usize) -> Option<MaterializeTask> {
        let task = self.pending.remove(index)?;
        self.pending_bytes = self.pending_bytes.saturating_sub(task.queued_bytes);
        Some(task)
    }
}

/// 估算一项延迟物化任务排队期间持有的内存（扫描线 IR 或回退路径的整份文本）。
fn estimated_job_bytes(job: &PendingGcodeJob) -> usize {
    job.deferred
        .single_pass_lines
        .saturating_mul(ESTIMATED_IR_BYTES_PER_LINE)
}

/// 新任务是否改在请求线程同步落盘：无存活工作线程、队列已满，或加入后排队内存超预算
/// （队列为空时总允许入队一项，避免大图永远走同步路径）。
fn should_materialize_inline(
    active_workers: usize,
    pending_len: usize,
    pending_bytes: usize,
    job_bytes: usize,
) -> bool {
    active_workers == 0
        || pending_len >= MAX_QUEUE_LEN
        || (pending_len > 0 && pending_bytes.saturating_add(job_bytes) > MAX_QUEUED_IR_BYTES)
}

/// 同一取代键上新预览与已登记预览的先后判定结果。
enum SupersedeDecision {
    /// 没有更早的在册预览，或旧预览已不在册：照常入队。
    Fresh,
    /// 本预览较新，取代这个旧预览。
    Supersedes(Arc<MaterializationSlot>),
    /// 同键已有生成更晚的预览在册：本预览已过时。
    Stale,
}

#[derive(Default)]
struct SlotRegistry {
    by_workflow: HashMap<String, Arc<MaterializationSlot>>,
    by_file: HashMap<String, Arc<MaterializationSlot>>,
    /// 取代键 → （生成序号, workflow_id）：该键下生成最晚的预览。
    by_source_latest: HashMap<String, (u64, String)>,
}

impl SlotRegistry {
    /// 按生成序号（而非入队先后）判定新旧并登记最新者。
    fn claim_latest(&mut self, key: &str, seq: u64, workflow_id: &str) -> SupersedeDecision {
        if let Some((latest_seq, latest_id)) = self.by_source_latest.get(key)
            && latest_id != workflow_id
            && *latest_seq > seq
            && self.by_workflow.contains_key(latest_id)
        {
            return SupersedeDecision::Stale;
        }
        match self
            .by_source_latest
            .insert(key.to_owned(), (seq, workflow_id.to_owned()))
        {
            Some((_, prev_id)) if prev_id != workflow_id => self
                .by_workflow
                .get(&prev_id)
                .cloned()
                .map_or(SupersedeDecision::Fresh, SupersedeDecision::Supersedes),
            _ => SupersedeDecision::Fresh,
        }
    }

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
            .retain(|_, (_, wf_id)| self.by_workflow.contains_key(wf_id));
    }
}

#[cfg(feature = "test-fixtures")]
mod fixture;

struct MaterializerShared {
    #[cfg(feature = "test-fixtures")]
    before_write: fixture::Gate,
    queue: Mutex<MaterializerQueue>,
    queue_cv: Condvar,
    slots: RwLock<SlotRegistry>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    finish_seq: AtomicU64,
    generation_seq: AtomicU64,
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
                    pending_bytes: 0,
                    shutdown: false,
                    active_workers: 0,
                }),
                queue_cv: Condvar::new(),
                slots: RwLock::new(SlotRegistry::default()),
                workers: Mutex::new(Vec::new()),
                finish_seq: AtomicU64::new(1),
                generation_seq: AtomicU64::new(1),
                #[cfg(feature = "test-fixtures")]
                before_write: fixture::Gate::default(),
            }),
        }
    }

    /// 预览生成开始时领取序号：同一取代键内按它判断新旧，生成较早却后入队的预览不会取代较新的预览。
    pub(crate) fn next_generation_seq(&self) -> u64 {
        self.shared.generation_seq.fetch_add(1, Ordering::Relaxed)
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
                .retain(|_, (_, wf_id)| wf_id != &slot.workflow_id);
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
        mut job: PendingGcodeJob,
        target: MaterializeStoreTarget,
    ) {
        if slot.cancel.load(Ordering::Acquire) || target.shutdown_requested.load(Ordering::Acquire)
        {
            target.twin_bundle_cache.remove_pending(&job.gcode_file);
            let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
            slot.finish(SlotState::Cancelled(slot.resolved_cancel_reason()), seq);
            return;
        }
        if job.generation_seq == 0 {
            job.generation_seq = self.next_generation_seq();
        }
        if !job.source_key.is_empty() {
            let decision = self
                .shared
                .slots
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .claim_latest(&job.source_key, job.generation_seq, &slot.workflow_id);
            match decision {
                SupersedeDecision::Fresh => {}
                SupersedeDecision::Supersedes(prev) => {
                    let reason = "该预览已被新预览取代，未落盘刀路，请使用最新预览或重新生成";
                    prev.request_cancel(reason);
                    target.twin_bundle_cache.remove_pending(&prev.gcode_file);
                    self.evict_queued_task(&prev.workflow_id, reason);
                }
                SupersedeDecision::Stale => {
                    let reason =
                        "该预览生成期间已有更新的预览，未落盘刀路，请使用最新预览或重新生成";
                    slot.request_cancel(reason);
                    target.twin_bundle_cache.remove_pending(&job.gcode_file);
                    let seq = self.shared.finish_seq.fetch_add(1, Ordering::Relaxed);
                    slot.finish(SlotState::Cancelled(reason.to_owned()), seq);
                    return;
                }
            }
        }
        self.ensure_workers_started();

        let queued_bytes = estimated_job_bytes(&job);
        let task = MaterializeTask {
            slot: Arc::clone(&slot),
            job,
            target,
            queued_bytes,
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
            } else if should_materialize_inline(
                queue.active_workers,
                queue.pending.len(),
                queue.pending_bytes,
                queued_bytes,
            ) {
                Dispatch::InlineFallback(task)
            } else {
                queue.pending_bytes = queue.pending_bytes.saturating_add(queued_bytes);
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
                queue.take_at(pos)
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

    fn workflow_slot(&self, id: &str) -> Option<Arc<MaterializationSlot>> {
        self.shared.slots.read().ok()?.by_workflow.get(id).cloned()
    }

    /// 取消指定 `workflow_id` 的在途后台物化；若已取消或已入队，立即置位取消并清理挂起的孪生缓存。
    pub(crate) fn cancel_workflow(&self, workflow_id: &str, twin_bundle_cache: &TwinBundleCache) {
        if let Some(slot) = self.workflow_slot(workflow_id) {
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
        self.ensure_workflow_ready_cancellable(workflow_id, None)
    }

    /// 可响应外部取消令牌（启动作废 / 急停）的延迟 `.gcode` 物化等待。
    pub(crate) fn ensure_workflow_ready_cancellable(
        &self,
        workflow_id: &str,
        cancel: Option<&laser_device::CancellationToken>,
    ) -> Result<(), (u16, serde_json::Value)> {
        let Some(slot) = self.workflow_slot(workflow_id) else {
            return Ok(());
        };
        #[cfg(feature = "test-fixtures")]
        self.shared.before_write.release();
        wait_for_slot_cancellable(&slot, cancel)
    }

    /// 按 `.gcode` 文件名阻塞等待延迟物化完成（供 `/preview?path=*.gcode` 与 `&download=1` 使用）。
    pub(crate) fn ensure_file_ready(&self, filename: &str) -> Result<(), (u16, serde_json::Value)> {
        let Some(slot) = self.file_slot(filename) else {
            return Ok(());
        };
        wait_for_slot(&slot)
    }

    /// 取按 `.gcode` 文件名登记的后台物化槽位（非延迟物化或已被清出登记表时返回 `None`）。
    pub(crate) fn file_slot(&self, file: &str) -> Option<Arc<MaterializationSlot>> {
        self.shared.slots.read().ok()?.by_file.get(file).cloned()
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
                while let Some(task) = queue.take_at(0) {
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

/// 阻塞等待槽位落盘冻结并返回冻结的 SHA-256；取消、失败或超时返回原因文字。
pub(crate) fn wait_frozen_sha256(slot: &MaterializationSlot) -> Result<String, String> {
    match wait_for_slot(slot) {
        Ok(()) => slot
            .frozen_sha256
            .get()
            .cloned()
            .ok_or_else(|| "后台刀路已落盘但未记下冻结的 SHA-256".to_owned()),
        Err((_, body)) => Err(body
            .get("result")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("后台刀路物化未完成")
            .to_owned()),
    }
}

fn wait_for_slot(slot: &MaterializationSlot) -> Result<(), (u16, serde_json::Value)> {
    wait_for_slot_cancellable(slot, None)
}

fn wait_for_slot_cancellable(
    slot: &MaterializationSlot,
    cancel: Option<&laser_device::CancellationToken>,
) -> Result<(), (u16, serde_json::Value)> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    let mut guard = slot
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        if cancel.is_some_and(laser_device::CancellationToken::is_cancelled) {
            return Err((
                409,
                failure(
                    "启动请求在等待刀路落盘期间已作废或取消，未向设备发送",
                    Some(serde_json::json!({ "error_code": "launch_voided" })),
                ),
            ));
        }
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
                let step = if cancel.is_some() {
                    remaining.min(Duration::from_millis(25))
                } else {
                    remaining
                };
                let (next, _) = slot
                    .cv
                    .wait_timeout(guard, step)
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
                if let Some(task) = queue.take_at(0) {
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
    let MaterializeTask {
        slot, job, target, ..
    } = task;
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

    #[cfg(feature = "test-fixtures")]
    shared.before_write.wait();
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
            let _ = slot.frozen_sha256.set(gcode_sha.clone());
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
        if let (Some(binding), Some(map)) = (
            root.get("artifacts")
                .and_then(|v| v.get("machine_binding"))
                .cloned(),
            snapshot.as_object_mut(),
        ) {
            map.insert("machine_binding".into(), binding);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_deferred() -> DeferredRasterGcode {
        let (w, h) = (24usize, 12usize);
        let mut bmp = laser_core::raster::FlatGrid::new(w, h, 255);
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                if (x * 7 + y * 11) % 3 == 0 {
                    bmp.data[y * w + x] = 0;
                }
            }
        }
        let plan = laser_core::raster::raster_plan_flat(&bmp, "horizontal", "scanline").unwrap();
        let opts = laser_core::gcode::RasterWriterOptions {
            pixel_size_mm: 0.1,
            overscan_mm: 1.0,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 500,
            feed_rate: 1800,
            laser_mode: "M4",
            snake_scan: true,
            material: None,
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        laser_core::gcode::prepare_raster_deferred(
            &plan,
            w,
            h,
            &opts,
            1,
            &laser_core::gcode::MotionProfile::default(),
        )
        .unwrap()
    }

    struct Fixture {
        dir: tempfile::TempDir,
        materializer: GcodeMaterializer,
        target: MaterializeStoreTarget,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                materializer: GcodeMaterializer::new(),
                target: MaterializeStoreTarget {
                    store: None,
                    workflows: Arc::new(Mutex::new(BTreeMap::new())),
                    twin_bundle_cache: Arc::new(TwinBundleCache::new()),
                    twin_event_wake: Arc::new(GuardianWake::new()),
                    shutdown_requested: Arc::new(AtomicBool::new(false)),
                },
            }
        }

        /// 走真实两阶段：登记内存 workflow → 预占槽位 → 入队。
        fn submit(&self, workflow_id: &str, source_key: &str, generation_seq: u64) -> PathBuf {
            let gcode_file = format!("{workflow_id}.gcode");
            let gcode_path = self.dir.path().join(&gcode_file);
            self.target.workflows.lock().unwrap().insert(
                workflow_id.to_owned(),
                serde_json::json!({"status": "preview_ready", "artifacts": {"gcode_file": gcode_file}}),
            );
            let slot = self
                .materializer
                .reserve_slot(workflow_id.to_owned(), gcode_file.clone());
            self.materializer.enqueue_reserved(
                slot,
                PendingGcodeJob {
                    deferred: tiny_deferred(),
                    gcode_path: gcode_path.clone(),
                    gcode_file,
                    source_key: source_key.to_owned(),
                    generation_seq,
                    material: "椴木".into(),
                    thickness_mm: 3.0,
                    air_assist_notice: None,
                    air_assist: None,
                    is_draw: false,
                },
                self.target.clone(),
            );
            gcode_path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.materializer.shutdown();
        }
    }

    #[test]
    fn supersede_decision_follows_generation_order_within_one_scope_key() {
        let mut reg = SlotRegistry::default();
        for wf in ["wf-old", "wf-new", "wf-newer", "wf-other"] {
            reg.by_workflow.insert(
                wf.to_owned(),
                Arc::new(MaterializationSlot::new(
                    wf.to_owned(),
                    format!("{wf}.gcode"),
                )),
            );
        }
        let key = "loopback|tcp:a|img:x";
        // 生成较晚（seq 2）的先入队
        assert!(matches!(
            reg.claim_latest(key, 2, "wf-new"),
            SupersedeDecision::Fresh
        ));
        // 生成较早（seq 1）的后入队：过时，不能反杀较新的
        assert!(matches!(
            reg.claim_latest(key, 1, "wf-old"),
            SupersedeDecision::Stale
        ));
        assert_eq!(reg.by_source_latest[key], (2, "wf-new".to_owned()));
        // 另一台机器（另一取代键）的预览互不影响
        assert!(matches!(
            reg.claim_latest("loopback|tcp:b|img:x", 1, "wf-other"),
            SupersedeDecision::Fresh
        ));
        // 生成更晚的预览取代在册的较新者
        match reg.claim_latest(key, 3, "wf-newer") {
            SupersedeDecision::Supersedes(prev) => assert_eq!(prev.workflow_id, "wf-new"),
            _ => panic!("seq 3 应取代 seq 2"),
        }
    }

    #[test]
    fn stale_preview_enqueued_late_is_cancelled_and_newer_one_materializes() {
        let fx = Fixture::new();
        let old_seq = fx.materializer.next_generation_seq();
        let new_seq = fx.materializer.next_generation_seq();
        let key = "loopback|tcp:a|img:x";
        let new_path = fx.submit("wf-new", key, new_seq);
        let old_path = fx.submit("wf-old", key, old_seq);

        assert!(fx.materializer.ensure_workflow_ready("wf-new").is_ok());
        assert!(new_path.is_file(), "较新的预览必须落盘");
        let (status, body) = fx
            .materializer
            .ensure_workflow_ready("wf-old")
            .expect_err("过时预览应被取消");
        assert_eq!(status, 409, "{body}");
        assert!(!old_path.exists(), "过时预览不得留下刀路文件");

        // 冻结 SHA-256 可供过程记录按值校验
        let slot = fx.materializer.file_slot("wf-new.gcode").unwrap();
        let sha = wait_frozen_sha256(&slot).unwrap();
        assert_eq!(sha, crate::sha256_hex(&std::fs::read(&new_path).unwrap()));
        let old_slot = fx.materializer.file_slot("wf-old.gcode").unwrap();
        assert!(wait_frozen_sha256(&old_slot).is_err());
    }

    #[test]
    fn previews_for_different_machines_do_not_cancel_each_other() {
        let fx = Fixture::new();
        let seq_a = fx.materializer.next_generation_seq();
        let seq_b = fx.materializer.next_generation_seq();
        let path_a = fx.submit("wf-a", "loopback|tcp:a|img:x", seq_a);
        let path_b = fx.submit("wf-b", "loopback|tcp:b|img:x", seq_b);
        assert!(fx.materializer.ensure_workflow_ready("wf-a").is_ok());
        assert!(fx.materializer.ensure_workflow_ready("wf-b").is_ok());
        assert!(path_a.is_file() && path_b.is_file());
    }

    #[test]
    fn queued_ir_memory_is_capped_by_byte_budget() {
        // 无工作线程或队列已满：同步落盘
        assert!(should_materialize_inline(0, 0, 0, 1));
        assert!(should_materialize_inline(2, MAX_QUEUE_LEN, 0, 1));
        // 队列为空时单项总允许入队，即便超过预算
        assert!(!should_materialize_inline(2, 0, 0, MAX_QUEUED_IR_BYTES * 4));
        // 加入后不超预算：入队
        assert!(!should_materialize_inline(
            2,
            3,
            MAX_QUEUED_IR_BYTES / 2,
            MAX_QUEUED_IR_BYTES / 2
        ));
        // 加入后超预算：改同步落盘，不再堆内存
        assert!(should_materialize_inline(
            2,
            1,
            MAX_QUEUED_IR_BYTES / 2,
            MAX_QUEUED_IR_BYTES / 2 + 1
        ));
        // 估算随刀路行数增长且不为零
        let job_bytes = estimated_job_bytes(&PendingGcodeJob {
            deferred: tiny_deferred(),
            gcode_path: PathBuf::new(),
            gcode_file: String::new(),
            source_key: String::new(),
            generation_seq: 0,
            material: String::new(),
            thickness_mm: 3.0,
            air_assist_notice: None,
            air_assist: None,
            is_draw: false,
        });
        assert!(job_bytes >= ESTIMATED_IR_BYTES_PER_LINE);
    }
}
