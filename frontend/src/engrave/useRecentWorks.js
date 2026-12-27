import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { recentTaskRecall } from "../shared/engrave/workbenchParams.js";

export const ENGRAVED_STATUS_FILTER = Object.freeze(["sending", "completed", "cancelled", "failed"]);

/**
 * “最近刻过”前端补筛（00-总则 #18）：
 * 仅保留真正发过的记录；其中 `cancelled` 必须有 `send_result` 才算刻过（等待批准时取消的没有）。
 */
export function filterEngravedWorks(workflows) {
  if (!Array.isArray(workflows)) return [];
  return workflows.filter((wf) => {
    if (!wf?.workflow_id) return false;
    if (wf.status === "cancelled") return Boolean(wf.send_result);
    return wf.status === "sending" || wf.status === "completed" || wf.status === "failed";
  });
}

/**
 * 最近任务 / 最近刻过列表 Hook：
 * - 用 `loadSeq` 序号丢弃迟到的旧响应；
 * - 选历史作品仅用于回填参数并重新出预览，绝不跳过预览直接发。
 */
export function useRecentWorks({
  limit = 20,
  engravedOnly = false,
  recallableOnly = true,
  originFilter = null,
  sourceFilter = null,
  autoLoad = false,
  postJsonFn = postJson,
} = {}) {
  const [items, setItems] = useState([]);
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("idle"); // idle | loading | ready | error
  const [error, setError] = useState("");
  const loadSeqRef = useRef(0);
  const postJsonRef = useRef(postJsonFn);
  postJsonRef.current = postJsonFn;

  const reload = useCallback(async () => {
    const seq = ++loadSeqRef.current;
    setLoading(true);
    setStatus("loading");
    setError("");
    try {
      const body = { action: "recent" };
      if (engravedOnly) {
        body.status_filter = [...ENGRAVED_STATUS_FILTER];
        if (Number.isInteger(limit) && limit > 0) body.limit = limit;
      }
      if (originFilter) body.origin_filter = originFilter;
      if (sourceFilter) body.source_filter = sourceFilter;

      const res = await postJsonRef.current("/api/workflow", body);
      if (seq !== loadSeqRef.current) return [];
      const list = Array.isArray(res?.data?.result?.workflows) ? res.data.result.workflows : [];
      if (!res?.ok || !res.data?.success) {
        const msg = res?.data?.result || `读取失败（HTTP ${res?.status ?? 0}）`;
        setStatus("error");
        setError(msg);
        setLoading(false);
        return [];
      }
      let next = engravedOnly ? filterEngravedWorks(list) : list.filter((wf) => Boolean(wf?.workflow_id));
      if (recallableOnly) {
        next = next.filter((wf) => Boolean(recentTaskRecall(wf)));
      }
      if (Number.isInteger(limit) && limit > 0) {
        next = next.slice(0, limit);
      }
      setItems(next);
      setStatus("ready");
      setLoading(false);
      return next;
    } catch (err) {
      if (seq !== loadSeqRef.current) return [];
      const msg = err?.message || String(err);
      setStatus("error");
      setError(msg);
      setLoading(false);
      return [];
    }
  }, [engravedOnly, limit, originFilter, recallableOnly, sourceFilter]);

  useEffect(() => {
    if (autoLoad) void reload();
  }, [autoLoad, reload]);

  return {
    items,
    loading,
    status,
    error,
    reload,
  };
}
