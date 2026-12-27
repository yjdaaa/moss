import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { recentTaskRecall } from "../shared/engrave/workbenchParams.js";

export const ENGRAVED_STATUS_FILTER = Object.freeze(["sending", "completed", "cancelled", "failed"]);
export const RECENT_WORKFLOWS_MAX_LIMIT = 200;

/**
 * “最近刻过”前端补筛（00-总则 #18）：
 * 仅保留真正发过的记录；其中 `cancelled` 必须有 `send_result` 才算刻过（等待批准时取消的没有），排除草稿。
 */
export function filterEngravedWorks(workflows) {
  if (!Array.isArray(workflows)) return [];
  return workflows.filter((wf) => {
    if (!wf?.workflow_id || wf.draft === true) return false;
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
  includeDrafts = null,
  originFilter = null,
  sourceFilter = null,
  autoLoad = false,
  postJsonFn = postJson,
} = {}) {
  const [items, setItems] = useState([]);
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("idle"); // idle | loading | ready | error
  const [error, setError] = useState("");
  const [reachedLimit, setReachedLimit] = useState(false);
  const loadSeqRef = useRef(0);
  const postJsonRef = useRef(postJsonFn);
  postJsonRef.current = postJsonFn;

  const effectiveLimit = Number.isInteger(limit) && limit > 0
    ? Math.min(limit, RECENT_WORKFLOWS_MAX_LIMIT)
    : 0;

  const reload = useCallback(async ({ silent = false } = {}) => {
    const seq = ++loadSeqRef.current;
    if (!silent) {
      setLoading(true);
      setStatus("loading");
    }
    setError("");
    try {
      const body = { action: "recent" };
      if (effectiveLimit > 0) body.limit = effectiveLimit;
      if (engravedOnly) {
        body.status_filter = [...ENGRAVED_STATUS_FILTER];
      }
      if (typeof includeDrafts === "boolean") {
        body.include_drafts = includeDrafts;
      } else if (engravedOnly) {
        body.include_drafts = false;
      }
      if (originFilter) body.origin_filter = originFilter;
      if (sourceFilter) body.source_filter = sourceFilter;

      const res = await postJsonRef.current("/api/workflow", body);
      if (seq !== loadSeqRef.current) return [];
      const list = Array.isArray(res?.data?.result?.workflows) ? res.data.result.workflows : [];
      if (!res?.ok || !res.data?.success) {
        const msg = res?.data?.result || `读取失败（HTTP ${res?.status ?? 0}）`;
        if (!silent) {
          setStatus("error");
          setError(msg);
          setLoading(false);
        }
        return [];
      }
      setReachedLimit(effectiveLimit > 0 && list.length >= effectiveLimit);
      let next = engravedOnly ? filterEngravedWorks(list) : list.filter((wf) => Boolean(wf?.workflow_id));
      if (recallableOnly) {
        next = next.filter((wf) => Boolean(recentTaskRecall(wf)));
      }
      if (effectiveLimit > 0) {
        next = next.slice(0, effectiveLimit);
      }
      setItems(next);
      setStatus("ready");
      setLoading(false);
      return next;
    } catch (err) {
      if (seq !== loadSeqRef.current) return [];
      const msg = err?.message || String(err);
      if (!silent) {
        setStatus("error");
        setError(msg);
        setLoading(false);
      }
      return [];
    }
  }, [effectiveLimit, engravedOnly, includeDrafts, originFilter, recallableOnly, sourceFilter]);

  useEffect(() => {
    if (autoLoad) void reload();
  }, [autoLoad, reload]);

  return {
    items,
    loading,
    status,
    error,
    reachedLimit,
    reload,
  };
}
