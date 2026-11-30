/**
 * 高频轮询守卫（2026-11-05）：setInterval 每个节拍调用 `tick()`。
 * - 上一次请求还没返回时跳过本节拍，不叠加并发请求；
 * - `task(isCurrent)` 收到 `isCurrent()`，在 `invalidate()`（卸载、切换间隔）之后返回的旧响应应丢弃。
 * `tick()` 返回 Promise<boolean>：true 表示本节拍真正发出了请求。
 */
export function createPollRunner(task) {
  let pending = false;
  let generation = 0;
  const tick = async () => {
    if (pending) return false;
    pending = true;
    const mine = generation;
    try {
      await task(() => mine === generation);
    } catch (_error) {
      // 由 task 自己处理错误；守卫只负责释放占用
    } finally {
      pending = false;
    }
    return true;
  };
  tick.invalidate = () => {
    generation += 1;
  };
  tick.isPending = () => pending;
  return tick;
}

/**
 * 基于 `/api/system/info` 签名的条件轮询器（2026-11-30 轮询减负）：
 * - `sig === null`（尚未拿到首包，或后端查询出错返回 `null`）：`tickInterval()` 每轮照常拉取，绝不静默停轮询；
 *   若此前已同步过字符串签名，退回 `null` 时立即唤醒拉取一次。
 * - `typeof sig === "string"` 且等于最近一次成功同步时的快照签名、同时 `isIdle()` 为真：`tickInterval()` 跳过空转请求。
 * - `sig` 字符串变化：`updateSig(nextSig)` 立即唤醒拉取；若上一轮请求尚在途中，待其落地后自动补拉最新签名。
 */
export function createSigGatedPoller({ initialSig = null, isIdle, fetchAndApply }) {
  let currentSig = typeof initialSig === "string" ? initialSig : null;
  let lastSyncedSig = null;
  let disposed = false;

  const runner = createPollRunner(async (isCurrent) => {
    const snapSig = currentSig;
    const applied = await fetchAndApply(isCurrent);
    if (disposed || !isCurrent() || !applied) return;
    lastSyncedSig = snapSig;
    if (typeof currentSig === "string" && currentSig !== snapSig) {
      queueMicrotask(() => {
        if (!disposed) void runner();
      });
    }
  });

  return {
    sync: () => runner(),
    tickInterval: () => {
      if (currentSig !== null && currentSig === lastSyncedSig && isIdle()) {
        return Promise.resolve(false);
      }
      return runner();
    },
    updateSig: (nextRawSig) => {
      const nextSig = typeof nextRawSig === "string" ? nextRawSig : null;
      currentSig = nextSig;
      if (nextSig === null) {
        if (lastSyncedSig !== null) {
          return runner();
        }
        return Promise.resolve(false);
      }
      if (nextSig !== lastSyncedSig) {
        return runner();
      }
      return Promise.resolve(false);
    },
    invalidate: () => {
      disposed = true;
      runner.invalidate();
    },
    getLastSyncedSig: () => lastSyncedSig,
  };
}
