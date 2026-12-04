import { useCallback, useEffect, useRef, useState } from "react";

/**
 * 单条删除的“先隐藏、5 秒内可撤销”（T1）。
 *
 * - `schedule(item, commit)`：立即把 item 记为待删（`isPending(id)` 为 true，列表据此隐藏），
 *   `delayMs` 后才调用 `commit(item)`；撤销则不调用。
 * - 同一时刻每个 id 一个计时器；再删另一条互不影响，各自独立撤销。
 * - 组件卸载时立刻提交所有待删项（用户已看到“已删除”，不能悄悄丢掉）。
 * - `commit` 抛错时该条恢复显示并交给 `onError`。
 */
export const UNDO_DELETE_MS = 5000;

export function useUndoableDelete({ delayMs = UNDO_DELETE_MS, idOf = (item) => item.id, onError } = {}) {
  const [pending, setPending] = useState([]);
  const entries = useRef(new Map());
  const optionsRef = useRef({ idOf, onError });
  optionsRef.current = { idOf, onError };

  const drop = useCallback((id) => {
    setPending((list) => list.filter((entry) => entry.id !== id));
  }, []);

  const run = useCallback(
    async (id) => {
      const entry = entries.current.get(id);
      if (!entry) return;
      entries.current.delete(id);
      window.clearTimeout(entry.timer);
      try {
        await entry.commit(entry.item);
        drop(id);
      } catch (err) {
        drop(id);
        optionsRef.current.onError?.(err, entry.item);
      }
    },
    [drop],
  );

  const schedule = useCallback(
    (item, commit) => {
      const id = optionsRef.current.idOf(item);
      if (entries.current.has(id)) return;
      const timer = window.setTimeout(() => void run(id), delayMs);
      entries.current.set(id, { item, commit, timer });
      setPending((list) => [...list, { id, item }]);
    },
    [delayMs, run],
  );

  const undo = useCallback(
    (id) => {
      const entry = entries.current.get(id);
      if (!entry) return;
      window.clearTimeout(entry.timer);
      entries.current.delete(id);
      drop(id);
    },
    [drop],
  );

  useEffect(
    () => () => {
      for (const [id, entry] of entries.current) {
        window.clearTimeout(entry.timer);
        entries.current.delete(id);
        try {
          Promise.resolve(entry.commit(entry.item)).catch(() => {});
        } catch (_err) {
          // 卸载时已无处展示错误
        }
      }
    },
    [],
  );

  const isPending = useCallback((id) => pending.some((entry) => entry.id === id), [pending]);
  return { pending, isPending, schedule, undo };
}
