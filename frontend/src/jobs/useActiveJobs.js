import { useCallback, useEffect, useRef, useState } from "react";
import { apiFetch, DEFAULT_READ_TIMEOUT_MS, getJson, JOB_WAKEUP_EVENT, postJson } from "../api/client.js";
import { showAlert, showConfirm } from "../ui/appDialog.js";
import { exportFile, savedMessage } from "../shared/lib/saveFile.js";
import { runExclusive } from "../shared/engrave/workbenchParams.js";
import {
  JOB_LINGER_MS,
  JOB_POLL_MS,
  acknowledgeAirOffPayload,
  acknowledgeStopPayload,
  cancelPayload,
  framingControlNote,
  framingControlPayload,
  jobGcodeUrl,
  jobsView,
  manualAirOffAlertsView,
} from "../shared/job/jobProgressState.js";

const JOB_WAKE_GRACE_MS = 3500;
/** 停机/气泵确认请求超时上限（毫秒），避免后端挂起一直锁死红条。 */
export const ACKNOWLEDGE_TIMEOUT_MS = 10_000;

function gcodeFilenameFromUrl(url, fallback) {
  try {
    const parsed = new URL(url, "http://localhost");
    const raw = parsed.searchParams.get("path") || parsed.pathname;
    const name = raw.split(/[\\/]/).pop();
    return name && name.includes(".") ? name : fallback;
  } catch {
    return fallback;
  }
}

/**
 * 全局激光任务进度轮询与操作（shell.md 3.8）。
 * App 级挂载一次，供顶栏胶囊、任务进度浮层、提示栈等共用。
 * 数据只读 `/api/jobs/stop-targets` 与 `/api/workflow {status}` 补图层；不点按钮不发任何写请求。
 */
export function useActiveJobs({
  activeJobCount = null,
  enabled = true,
  pollMs = JOB_POLL_MS,
  lingerMs = JOB_LINGER_MS,
  ackTimeoutMs = ACKNOWLEDGE_TIMEOUT_MS,
  getJsonFn = getJson,
  postJsonFn = postJson,
  apiFetchFn = apiFetch,
  showAlertFn = showAlert,
  showConfirmFn = showConfirm,
  exportFileFn = exportFile,
} = {}) {
  const [jobs, setJobs] = useState([]);
  const [airAlerts, setAirAlerts] = useState([]);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [lingering, setLingering] = useState(false);
  const [busy, setBusy] = useState(false);
  const [downloading, setDownloading] = useState(false);

  const alive = useRef(true);
  const lingerTimer = useRef(null);
  const activeJobCountRef = useRef(activeJobCount);
  activeJobCountRef.current = activeJobCount;
  const wakePollRef = useRef(null);
  const refreshPollRef = useRef(null);
  const wakeUntilRef = useRef(0);
  const lastPayloadRef = useRef(null);
  const layersByWfRef = useRef(new Map());
  const fetchingLayersRef = useRef(new Set());
  const resumeFramingFlowRef = useRef(false);
  const busyRef = useRef(busy);
  busyRef.current = busy;

  const depsRef = useRef(null);
  depsRef.current = {
    pollMs,
    lingerMs,
    ackTimeoutMs,
    getJsonFn,
    postJsonFn,
    apiFetchFn,
    showAlertFn,
    showConfirmFn,
    exportFileFn,
  };

  const ensureWorkflowLayers = useCallback((jobViews) => {
    for (const view of jobViews) {
      const wfId = view.workflowId;
      if (!wfId || view.framing || view.stateUnknown) continue;
      if (layersByWfRef.current.has(wfId) || fetchingLayersRef.current.has(wfId)) continue;
      fetchingLayersRef.current.add(wfId);
      depsRef.current
        .postJsonFn("/api/workflow", { action: "status", workflow_id: wfId }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
        .then((res) => {
          fetchingLayersRef.current.delete(wfId);
          if (!alive.current || !(res?.ok && res?.data?.success)) return;
          const layers = Array.isArray(res.data.result?.artifacts?.layers)
            ? res.data.result.artifacts.layers
            : [];
          layersByWfRef.current.set(wfId, layers);
          if (layers.length > 0 && lastPayloadRef.current) {
            const refreshed = jobsView(lastPayloadRef.current, { workflowLayers: layersByWfRef.current });
            setJobs((prev) => (JSON.stringify(prev) === JSON.stringify(refreshed) ? prev : refreshed));
          }
        })
        .catch(() => {
          fetchingLayersRef.current.delete(wfId);
        });
    }
  }, []);

  useEffect(() => {
    if (!enabled) return undefined;
    alive.current = true;
    let cancelled = false;
    let timer;
    let pollGen = 0;
    let activeController = null;
    const poll = async () => {
      const myGen = ++pollGen;
      clearTimeout(timer);
      activeController?.abort();
      activeController = typeof AbortController !== "undefined" ? new AbortController() : null;
      const res = await depsRef.current.getJsonFn("/api/jobs/stop-targets", {
        signal: activeController?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (cancelled || !alive.current || myGen !== pollGen) return;
      const rawJobs = res?.data?.result?.jobs;
      let hasJobs = false;
      let hasAirAlerts = false;
      let hadError = false;
      if (res?.ok && res?.data?.success && Array.isArray(rawJobs)) {
        lastPayloadRef.current = res.data.result;
        const next = jobsView(res.data.result, { workflowLayers: layersByWfRef.current });
        const nextAirAlerts = manualAirOffAlertsView(res.data.result);
        hasJobs = next.length > 0;
        hasAirAlerts = nextAirAlerts.length > 0;
        setError("");
        setAirAlerts((prev) => (JSON.stringify(prev) === JSON.stringify(nextAirAlerts) ? prev : nextAirAlerts));
        setJobs((previous) => {
          if (next.length === 0 && previous.length === 0) {
            return previous;
          }
          if (next.length === 0 && previous.length > 0) {
            if (!hasAirAlerts) {
              // 任务从运行列表消失：只说“已结束”，不冒充“雕刻成功”
              setLingering(true);
              clearTimeout(lingerTimer.current);
              lingerTimer.current = setTimeout(
                () => alive.current && setLingering(false),
                depsRef.current.lingerMs,
              );
            }
            return next;
          }
          if (
            next.length === previous.length &&
            JSON.stringify(next) === JSON.stringify(previous)
          ) {
            return previous;
          }
          return next;
        });
        ensureWorkflowLayers(next);
      } else {
        // 读取失败时明确说数据可能过期，不把上一次的百分比当成还在跑
        hadError = true;
        setError("读取任务进度失败，下面的进度可能已过期");
      }
      const hint = activeJobCountRef.current;
      const keepPolling =
        hint === null || hint > 0 || hasJobs || hasAirAlerts || hadError || Date.now() < wakeUntilRef.current;
      if (!cancelled && !document.hidden && keepPolling) {
        timer = setTimeout(poll, depsRef.current.pollMs);
      }
      return !hadError;
    };
    const wake = () => {
      if (!document.hidden && !cancelled) {
        clearTimeout(timer);
        return poll();
      }
      return Promise.resolve(false);
    };
    const onJobWakeup = () => {
      wakeUntilRef.current = Date.now() + JOB_WAKE_GRACE_MS;
      void wake();
    };
    wakePollRef.current = wake;
    refreshPollRef.current = () => {
      if (cancelled || !alive.current) return Promise.resolve(false);
      clearTimeout(timer);
      return poll();
    };
    void poll();
    document.addEventListener("visibilitychange", wake);
    if (typeof window !== "undefined") {
      window.addEventListener(JOB_WAKEUP_EVENT, onJobWakeup);
    }
    return () => {
      cancelled = true;
      alive.current = false;
      wakePollRef.current = null;
      refreshPollRef.current = null;
      activeController?.abort();
      clearTimeout(timer);
      clearTimeout(lingerTimer.current);
      document.removeEventListener("visibilitychange", wake);
      if (typeof window !== "undefined") {
        window.removeEventListener(JOB_WAKEUP_EVENT, onJobWakeup);
      }
    };
  }, [enabled, ensureWorkflowLayers]);

  useEffect(() => {
    if (enabled && typeof activeJobCount === "number" && activeJobCount > 0) {
      wakePollRef.current?.();
    }
  }, [enabled, activeJobCount]);

  const cancel = useCallback(async (view) => {
    if (!view.canCancel) {
      await depsRef.current.showAlertFn(view.cancelHint, { title: "无法温和取消", tone: "warning" });
      return;
    }
    const ok = await depsRef.current.showConfirmFn(
      "取消后不再下发后续 G-code，已发位置会被记成断点，可在工作台从断点续雕。",
      { title: "取消这次加工？", tone: "warning", confirmText: "取消加工" },
    );
    if (!ok) return;
    setBusy(true);
    setNote("");
    const res = await depsRef.current.postJsonFn("/api/workflow", cancelPayload(view));
    setBusy(false);
    setNote(res?.ok && res?.data?.success ? "已请求取消，正在停止下发" : `取消失败：${res?.data?.result || "请重试"}`);
  }, []);

  // 走边框（2026-11-18）：暂停 / 停止不用确认（只会让机器停下，不走互斥锁）；继续会让机器再动，先确认并防连点重入
  const controlFraming = useCallback(async (view, action) => {
    if (action === "resume") {
      if (busyRef.current) return undefined;
      return runExclusive(resumeFramingFlowRef, async () => {
        if (busyRef.current) return;
        const ok = await depsRef.current.showConfirmFn(
          "激光头会从停下的地方接着沿边框走，走完回到起点（不出光）。请确认机器周围没有障碍。",
          {
            title: "继续走边框？",
            tone: "warning",
            confirmText: "继续",
          },
        );
        if (!ok || busyRef.current) return;
        setBusy(true);
        setNote("");
        try {
          const res = await depsRef.current.postJsonFn("/api/safe-action", framingControlPayload(view, action));
          setNote(framingControlNote(action, res));
        } finally {
          setBusy(false);
        }
      });
    }
    setBusy(true);
    setNote("");
    try {
      const res = await depsRef.current.postJsonFn("/api/safe-action", framingControlPayload(view, action));
      setNote(framingControlNote(action, res));
    } finally {
      setBusy(false);
    }
  }, []);

  const refreshNow = useCallback(async () => {
    if (refreshPollRef.current) return Boolean(await refreshPollRef.current());
    return false;
  }, []);

  /**
   * 停机未确认与气泵确认共用单一提交入口：
   * - 显式传 timeoutMs，超时后如实提示“不知道有没有处理成功”并立刻重读后端；
   * - 只认 `result.acknowledged === true` 为已确认，不再本地猜删哪些条，统一立刻重读 `/api/jobs/stop-targets` 以后端为准；
   * - 重读失败保留红条并写明“已提交，正在重新读取”，由既有轮询续拉。
   */
  const submitAcknowledge = useCallback(async (payload, okNote) => {
    setBusy(true);
    setNote("");
    try {
      const res = await depsRef.current.postJsonFn("/api/jobs/acknowledge-stop", payload, {
        timeoutMs: depsRef.current.ackTimeoutMs,
      });
      if (res?.timedOut) {
        void refreshNow();
        const err = "确认请求超时，不知道有没有处理成功，正在重新读取最新状态";
        setNote(`确认超时：${err}`);
        return { ok: false, timedOut: true, error: err };
      }
      if (res?.ok && res?.data?.success) {
        const acked = res.data.result?.acknowledged === true;
        const synced = await refreshNow();
        if (!acked) {
          const err = synced ? "状态已变化，请核对当前提醒" : "状态已变化，正在重新读取";
          setNote(err);
          return { ok: false, error: err };
        }
        if (!synced) {
          const err = "已提交，正在重新读取";
          setNote(err);
          return { ok: false, error: err };
        }
        setNote(okNote);
        return { ok: true };
      }
      const err = (typeof res?.data?.result === "string" && res.data.result) || "确认失败，请重试";
      setNote(`确认失败：${err}`);
      return { ok: false, error: err };
    } catch (e) {
      const err = e?.message || "连接异常，请重试";
      setNote(`确认失败：${err}`);
      return { ok: false, error: err };
    } finally {
      setBusy(false);
    }
  }, [refreshNow]);

  const acknowledgeStop = useCallback(async (view) => {
    if (!view?.jobId) return { ok: false, error: "缺少任务编号" };
    return submitAcknowledge(acknowledgeStopPayload(view), "已确认设备停稳");
  }, [submitAcknowledge]);

  const acknowledgeAirOff = useCallback(async (alert) => {
    if (!alert?.jobId) return { ok: false, error: "缺少任务编号" };
    return submitAcknowledge(acknowledgeAirOffPayload(alert), "已确认手动关闭气泵");
  }, [submitAcknowledge]);

  const downloadGcode = useCallback(async (view) => {
    if (!view?.workflowId) {
      await depsRef.current.showAlertFn("这条任务没有关联的刀路记录，无法下载 G-code。", {
        title: "无法下载",
        tone: "warning",
      });
      return;
    }
    setDownloading(true);
    setNote("");
    try {
      const res = await depsRef.current.postJsonFn("/api/workflow", {
        action: "status",
        workflow_id: view.workflowId,
      });
      const url = jobGcodeUrl(res?.data?.result);
      if (!url) {
        await depsRef.current.showAlertFn("这个任务没有可下载的 G-code 文件（例如直接执行的单条指令）。", {
          title: "没有文件",
          tone: "info",
        });
        return;
      }
      const response = await depsRef.current.apiFetchFn(url);
      if (!response.ok) {
        throw new Error(`读取文件失败（HTTP ${response.status}）`);
      }
      const blob = await response.blob();
      const filename = gcodeFilenameFromUrl(url, `${view.workflowId}.gcode`);
      const saved = await depsRef.current.exportFileFn(blob, filename, "G-code ");
      if (alive.current) setNote(savedMessage("G-code ", saved));
    } catch (err) {
      const message = `下载 G-code 失败：${err?.message || err}`;
      if (alive.current) setNote(message);
      await depsRef.current.showAlertFn(message, { title: "下载失败", tone: "error" });
    } finally {
      if (alive.current) setDownloading(false);
    }
  }, []);

  return {
    jobs,
    airAlerts,
    error,
    lingering,
    busy,
    downloading,
    note,
    setNote,
    cancel,
    controlFraming,
    acknowledgeStop,
    acknowledgeAirOff,
    refreshNow,
    downloadGcode,
  };
}
