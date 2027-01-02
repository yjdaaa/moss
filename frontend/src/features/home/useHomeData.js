import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  EMERGENCY_KINDS,
  formatEmergencyMachineLabel,
  resolveEmergencyConfirmSpec,
} from "../../shared/alerts/emergencyAlerts.js";
import { emitDeviceLog } from "../../shared/device/deviceConnection.js";
import { estopPressCount, onEstopPressed } from "../../shared/job/estopBus.js";
import { createHeadSafeActionRunner, resolveHeadJogGuard } from "../../shared/device/registrationState.js";
import {
  RECENT_DRAFTS_REQUEST,
  RECENT_WORKS_REQUEST,
  filterEngravedWorks,
  findLatestDraft,
  resolveHomeBanners,
} from "./homeState.js";

const STORAGE_KEYS = Object.freeze({
  stopped: "moss_home_dismissed_stopped_v1",
  done: "moss_home_dismissed_done_v1",
  draft: "moss_home_dismissed_draft_v1",
});

function readIdSet(key) {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    const parsed = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((v) => typeof v === "string") : []);
  } catch {
    return new Set();
  }
}

function writeIdSet(key, set) {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify([...set].slice(-60)));
  } catch {
    // 存储受限时仅当前会话有效
  }
}

/**
 * 首页与「全部作品」共用数据源与横条动作（全部走真实接口与现有确认/门禁）。
 */
export function useHomeData({
  connectionStatus,
  connectionForm,
  dryRunStatus,
  activeJobsState,
  enabled = true,
  postJsonFn = postJson,
  unlockTimeoutMs = 25_000,
} = {}) {
  const [recentWorks, setRecentWorks] = useState([]);
  const [latestDraft, setLatestDraft] = useState(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [estopCount, setEstopCount] = useState(() => estopPressCount());
  const [justCompletedId, setJustCompletedId] = useState("");
  const [busyAction, setBusyAction] = useState("");
  const [dismissedStopped, setDismissedStopped] = useState(() => readIdSet(STORAGE_KEYS.stopped));
  const [dismissedDone, setDismissedDone] = useState(() => readIdSet(STORAGE_KEYS.done));
  const [dismissedDraft, setDismissedDraft] = useState(() => readIdSet(STORAGE_KEYS.draft));

  const postRef = useRef(postJsonFn);
  postRef.current = postJsonFn;
  const activeJobsRef = useRef(activeJobsState);
  activeJobsRef.current = activeJobsState;
  const reqSeqRef = useRef(0);

  const loadRecent = useCallback(async ({ silent = false } = {}) => {
    const seq = ++reqSeqRef.current;
    if (!silent) setLoading(true);
    const [worksRes, draftsRes] = await Promise.all([
      postRef.current("/api/workflow", RECENT_WORKS_REQUEST, { timeoutMs: DEFAULT_READ_TIMEOUT_MS }),
      postRef.current("/api/workflow", RECENT_DRAFTS_REQUEST, { timeoutMs: DEFAULT_READ_TIMEOUT_MS }),
    ]);
    if (seq !== reqSeqRef.current) return;
    if (worksRes?.ok && worksRes?.data?.success) {
      const list = filterEngravedWorks(worksRes.data.result?.workflows);
      setRecentWorks((prev) => (JSON.stringify(prev) === JSON.stringify(list) ? prev : list));
      setError("");
    } else if (!silent) {
      setError(worksRes?.data?.result || "读取最近作品失败");
    }
    if (draftsRes?.ok && draftsRes?.data?.success) {
      const nextDraft = findLatestDraft(draftsRes.data.result?.workflows);
      setLatestDraft((prev) => (prev?.workflow_id === nextDraft?.workflow_id && prev?.updated_at === nextDraft?.updated_at ? prev : nextDraft));
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    if (!enabled) return undefined;
    void loadRecent({ silent: false });
    const onWake = () => {
      void loadRecent({ silent: true });
    };
    const onVis = () => {
      if (!document.hidden) void loadRecent({ silent: true });
    };
    window.addEventListener(JOB_WAKEUP_EVENT, onWake);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.removeEventListener(JOB_WAKEUP_EVENT, onWake);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [enabled, loadRecent]);

  // 订阅急停计数变化，帮助横条准确区分“按过急停”与其他未知停机
  useEffect(() => onEstopPressed(() => {
    setEstopCount(estopPressCount());
  }), []);

  // 跟踪在途任务从运行态消失：重新拉取最近作品以展示“刻好了”或“停在 N%”横条
  const prevRunningWfIdRef = useRef("");
  const activeJobs = activeJobsState?.jobs;
  useEffect(() => {
    if (!enabled) return;
    const running = Array.isArray(activeJobs) ? activeJobs.find((j) => !j.stateUnknown && j.workflowId) : null;
    const runningId = running?.workflowId || "";
    const prevId = prevRunningWfIdRef.current;
    prevRunningWfIdRef.current = runningId;
    if (prevId && !runningId) {
      setJustCompletedId(prevId);
      void loadRecent({ silent: true });
    }
  }, [enabled, activeJobs, loadRecent]);

  const dismissStopped = useCallback((workflowId) => {
    if (!workflowId) return;
    setDismissedStopped((prev) => {
      const next = new Set(prev);
      next.add(workflowId);
      writeIdSet(STORAGE_KEYS.stopped, next);
      return next;
    });
  }, []);

  const dismissDone = useCallback((workflowId) => {
    if (!workflowId) return;
    setDismissedDone((prev) => {
      const next = new Set(prev);
      next.add(workflowId);
      writeIdSet(STORAGE_KEYS.done, next);
      return next;
    });
  }, []);

  const dismissDraft = useCallback((workflowId) => {
    if (!workflowId) return;
    setDismissedDraft((prev) => {
      const next = new Set(prev);
      next.add(workflowId);
      writeIdSet(STORAGE_KEYS.draft, next);
      return next;
    });
  }, []);

  const confirmEmergency = useCallback(async (item) => {
    const count = estopPressCount();
    const { message, ...options } = resolveEmergencyConfirmSpec(item);
    const confirmed = await showConfirm(message, {
      ...options,
      tone: "warning",
      cancelText: "取消",
      priority: "emergency",
    });
    if (!confirmed || count !== estopPressCount()) return { ok: false, cancelled: true };
    const jobs = activeJobsRef.current;
    return item.kind === EMERGENCY_KINDS.HALT
      ? jobs.acknowledgeStop(item.job)
      : jobs.acknowledgeAirOff(item.alert);
  }, []);

  const currentUnlockGuard = resolveHeadJogGuard({
    connectionForm: connectionForm || {},
    connectionStatus,
    overlayStatus: "idle",
    activeJobs,
    workingAction: busyAction,
  });

  const unlockAlarm = useCallback(async (item) => {
    const count = estopPressCount();
    const token = item.unlockToken;
    let stateChanged = false;
    if (!token) return { ok: false, error: "未取得报警凭证，请刷新后重新核对" };
    const machine = item.machineLabel || formatEmergencyMachineLabel(item.machineName, item.target);
    const run = createHeadSafeActionRunner({
      confirmFn: async (message, options) => (await showConfirm(message, {
        ...options,
        defaultFocus: "cancel",
        priority: "emergency",
        items: [{ label: "目标机器", value: machine }],
      })) && count === estopPressCount(),
      postFn: async (path, body) => {
        if (count !== estopPressCount()) return { data: { result: "已按急停，本次未发送" } };
        const res = await postRef.current(path, { ...body, unlock_token: token }, { timeoutMs: unlockTimeoutMs });
        if (res.timedOut) return { data: { result: "解除报警请求超时，不知道有没有处理成功，正在重新读取最新状态" } };
        if (res.status === 409 && res.data?.detail?.error_code === "state_changed") {
          stateChanged = true;
        }
        return res;
      },
      alertFn: (message, options) => options.tone === "info" && showAlert(message, options),
      onLog: (text, level) => emitDeviceLog("SAFE", text, level),
      onWorkingChange: setBusyAction,
    });
    const res = await run({ kind: "unlock" }, currentUnlockGuard);
    if (res.status === "cancelled") return { ok: false, cancelled: true };
    if (res.status === "ok" || res.status === "approval_required") return { ok: true };
    return { ok: false, stateChanged, error: res.message || "解除报警没有完成，请重试" };
  }, [currentUnlockGuard, unlockTimeoutMs]);

  const banners = useMemo(
    () =>
      resolveHomeBanners({
        activeJobs: activeJobsState?.jobs || [],
        connectionStatus,
        recentWorks,
        latestDraft,
        dryRunEnabled: Boolean(dryRunStatus?.enabled),
        justCompletedId,
        dismissedStoppedIds: dismissedStopped,
        dismissedDoneIds: dismissedDone,
        dismissedDraftIds: dismissedDraft,
      }),
    [
      activeJobsState?.jobs,
      connectionStatus,
      recentWorks,
      latestDraft,
      dryRunStatus?.enabled,
      justCompletedId,
      dismissedStopped,
      dismissedDone,
      dismissedDraft,
    ],
  );

  return {
    recentWorks,
    latestDraft,
    loading,
    error,
    banners,
    busyAction,
    dryRunEnabled: Boolean(dryRunStatus?.enabled),
    estopCount,
    dismissedStopped,
    unlockDisabled: currentUnlockGuard.disabled,
    unlockDisabledReason: currentUnlockGuard.reason || "",
    reload: loadRecent,
    dismissStopped,
    dismissDone,
    dismissDraft,
    confirmEmergency,
    unlockAlarm,
  };
}
