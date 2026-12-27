use super::memory_store::LegacyMapStore;
use crate::{
    ApiService, LaserEvent, LaserEventLevel, SharedLaserEventSink, emit_laser_event, unix_seconds,
};

impl ApiService {
    /// 在持久化 `RuntimeStore` 或内存兼容表上统一执行读写操作，消除双轨分支。
    pub(crate) fn with_effective_store<R>(
        &self,
        f: impl FnOnce(&dyn laser_runtime::RuntimeStore) -> R,
    ) -> R {
        if let Some(store) = self.store.as_deref() {
            f(store)
        } else {
            let fallback = LegacyMapStore {
                workflows: &self.workflows,
                calibrations: &self.calibrations,
            };
            f(&fallback)
        }
    }

    /// 读取 workflow / 标定记录（持久化存储优先，否则内存兼容表）。调用方不得持有内存表的锁。
    pub(crate) fn load_record_payload(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
    ) -> Option<serde_json::Value> {
        self.with_effective_store(|store| {
            store
                .get(kind, id)
                .ok()
                .flatten()
                .map(|record| record.payload)
        })
    }
}

/// 后台发送线程收尾与工作流状态转移并发控制：
/// - 常规单任务状态转移（预览保存、发送中写回、取消、终态收尾、延迟物化冻结）走 64 路 `workflow_id`
///   分片锁（`record_transition_guard_for`），先持共享读屏障再取对应分片锁，不同 `workflow_id`
///   完全并发，同一 `workflow_id` 严格串行；
/// - 宿主关停协调器（`record_transition_guard`）获取独占写屏障，保证停机清零不会与任何在途
///   终态写回并发竞争（锁序恒为 `barrier -> shard`，零死锁）。
const RECORD_TRANSITION_SHARDS: usize = 64;
static RECORD_TRANSITION_BARRIER: std::sync::RwLock<()> = std::sync::RwLock::new(());
static RECORD_TRANSITION_STRIPES: std::sync::OnceLock<
    [std::sync::Mutex<()>; RECORD_TRANSITION_SHARDS],
> = std::sync::OnceLock::new();

fn transition_stripes() -> &'static [std::sync::Mutex<()>; RECORD_TRANSITION_SHARDS] {
    RECORD_TRANSITION_STRIPES.get_or_init(|| std::array::from_fn(|_| std::sync::Mutex::new(())))
}

#[inline]
fn transition_shard_index(workflow_id: &str) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in workflow_id.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash as usize) & (RECORD_TRANSITION_SHARDS - 1)
}

/// 全局排他状态转移屏障（供 `laser_host::ShutdownCoordinator` 停机收尾使用）。
pub struct RecordTransitionGuard {
    _barrier: std::sync::RwLockWriteGuard<'static, ()>,
}

/// 单/双 `workflow_id` 分片状态转移守卫：字段按声明顺序释放（先按 LIFO 释放分片互斥锁，再释放读屏障）。
pub(crate) struct WorkflowTransitionGuard {
    _stripe_hi: Option<std::sync::MutexGuard<'static, ()>>,
    _stripe_lo: std::sync::MutexGuard<'static, ()>,
    _barrier: std::sync::RwLockReadGuard<'static, ()>,
}

pub fn record_transition_guard() -> RecordTransitionGuard {
    RecordTransitionGuard {
        _barrier: RECORD_TRANSITION_BARRIER
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    }
}

pub(crate) fn record_transition_guard_for(workflow_id: &str) -> WorkflowTransitionGuard {
    let barrier = RECORD_TRANSITION_BARRIER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stripe = transition_stripes()[transition_shard_index(workflow_id)]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    WorkflowTransitionGuard {
        _stripe_hi: None,
        _stripe_lo: stripe,
        _barrier: barrier,
    }
}

/// 按规范升序分片下标同时锁定两个 `workflow_id`（同分片自动去重），保证草稿替换绝不与单锁或反向双锁死锁。
pub(crate) fn record_transition_guard_for_pair(id_a: &str, id_b: &str) -> WorkflowTransitionGuard {
    let barrier = RECORD_TRANSITION_BARRIER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let idx_a = transition_shard_index(id_a);
    let idx_b = transition_shard_index(id_b);
    let stripes = transition_stripes();
    if idx_a == idx_b {
        let stripe_lo = stripes[idx_a]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        WorkflowTransitionGuard {
            _stripe_hi: None,
            _stripe_lo: stripe_lo,
            _barrier: barrier,
        }
    } else {
        let (lo, hi) = if idx_a < idx_b {
            (idx_a, idx_b)
        } else {
            (idx_b, idx_a)
        };
        let stripe_lo = stripes[lo]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let stripe_hi = stripes[hi]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        WorkflowTransitionGuard {
            _stripe_hi: Some(stripe_hi),
            _stripe_lo: stripe_lo,
            _barrier: barrier,
        }
    }
}

pub(crate) fn finalize_workflow_record(
    store: Option<&(dyn laser_runtime::RuntimeStore + Send + Sync)>,
    workflows: &std::sync::Arc<
        std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    >,
    calibrations: &std::sync::Arc<
        std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    >,
    event_sink: &SharedLaserEventSink,
    kind: laser_runtime::RecordKind,
    workflow_id: &str,
    status: &str,
    send_result: serde_json::Value,
) -> bool {
    let now = unix_seconds();
    let _transition = record_transition_guard_for(workflow_id);
    let fallback = LegacyMapStore {
        workflows,
        calibrations,
    };
    let effective_store: &dyn laser_runtime::RuntimeStore = match store {
        Some(store) => store,
        None => &fallback,
    };
    match effective_store.get(kind, workflow_id) {
        Ok(Some(mut stored)) => {
            // 关停协调器写入的 failed / result_unknown 是不可逆终态，后台发送线程收尾绝不得覆写为 cancelled 或 completed
            let already_result_unknown = stored.status.as_deref() == Some("failed")
                && stored
                    .payload
                    .get("send_result")
                    .and_then(|sr| sr.get("phase"))
                    .and_then(|v| v.as_str())
                    == Some("result_unknown");
            if already_result_unknown {
                return false;
            }
            // 取消请求可能已由 HTTP 层写入 cancelled；不要用 completed 覆盖用户取消
            let already_cancelled = stored.status.as_deref() == Some("cancelled")
                || stored.payload.get("status").and_then(|v| v.as_str()) == Some("cancelled");
            let final_status = if already_cancelled && status == "completed" {
                "cancelled"
            } else {
                status
            };
            stored.status = Some(final_status.into());
            let mut merged_send_result = send_result;
            crate::jobs::keep_launch_ids(
                stored.payload.get("send_result"),
                &mut merged_send_result,
            );
            if let Some(map) = stored.payload.as_object_mut() {
                map.insert(
                    "status".into(),
                    serde_json::Value::String(final_status.into()),
                );
                map.insert("updated_at".into(), serde_json::json!(now));
                map.insert("send_result".into(), merged_send_result);
            }
            if let Err(error) = effective_store.put(&stored) {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!("任务 {workflow_id} 终态落库失败: {error:?}"),
                );
                emit_laser_event(
                    event_sink,
                    LaserEvent {
                        level: LaserEventLevel::Warn,
                        text: format!(
                            "任务 {workflow_id} 结束状态写入数据库失败（{final_status}）"
                        ),
                        hint: Some(
                            "请检查运行目录磁盘空间与文件权限，并到设备旁核实实际停机状态".into(),
                        ),
                        detail: Some(format!("{error:?}")),
                    },
                );
                return false;
            }
            final_status == status
        }
        Ok(None) => false,
        Err(error) => {
            laser_runtime::app_log::warn(
                "laser-api",
                format!("任务 {workflow_id} 终态读取失败: {error:?}"),
            );
            emit_laser_event(
                event_sink,
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("任务 {workflow_id} 结束状态读取失败（{status}）"),
                    hint: Some("请检查运行目录数据库状态，并到设备旁核实实际停机状态".into()),
                    detail: Some(format!("{error:?}")),
                },
            );
            false
        }
    }
}
