import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  EMERGENCY_KINDS,
  formatEmergencyMachineLabel,
  resolveEmergencyConfirmSpec,
  validateEmergencyConfirmStillValid,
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

  // 1. 确认手动关气泵（确认后复核最新状态仍一致再提交，插队普通弹窗并默认焦点在取消）
  const acknowledgeAirOff = useCallback(async (alert) => {
    if (!alert?.jobId) return { ok: false, error: "缺少任务编号" };
    const confirmItem = { kind: EMERGENCY_KINDS.AIR_OFF, ...alert };
    const spec = resolveEmergencyConfirmSpec(confirmItem, {
      activeJobs: activeJobsRef.current?.jobs || [],
      airAlerts: activeJobsRef.current?.airAlerts || [],
    });
    const ok = await showConfirm(spec.message, {
      title: spec.title,
      tone: "warning",
      confirmText: spec.confirmText,
      cancelText: "取消",
      defaultFocus: spec.defaultFocus,
      items: spec.items,
      priority: "emergency",
    });
    if (!ok) return { ok: false, cancelled: true };
    const check = validateEmergencyConfirmStillValid(confirmItem, spec, {
      activeJobs: activeJobsRef.current?.jobs || [],
      airAlerts: activeJobsRef.current?.airAlerts || [],
    });
    if (!check.valid) return { ok: false, stale: true, error: check.error };
    setBusyAction("air-off");
    try {
      const res = await activeJobsRef.current?.acknowledgeAirOff?.(alert);
      return res || { ok: false, error: "确认失败，请重试" };
    } finally {
      setBusyAction("");
    }
  }, []);

  // 2. 急停 / 停机未确认 → 已确认停稳（确认后复核最新状态仍一致再提交，同任务或同机含气泵逐项写全）
  const acknowledgeHalt = useCallback(async (job) => {
    if (!job?.jobId) return { ok: false, error: "缺少任务编号" };
    const confirmItem = { kind: EMERGENCY_KINDS.HALT, ...job };
    const spec = resolveEmergencyConfirmSpec(confirmItem, {
      activeJobs: activeJobsRef.current?.jobs || [],
      airAlerts: activeJobsRef.current?.airAlerts || [],
    });
    const ok = await showConfirm(spec.message, {
      title: spec.title,
      tone: "warning",
      confirmText: spec.confirmText,
      cancelText: "取消",
      defaultFocus: spec.defaultFocus,
      items: spec.items,
      priority: "emergency",
    });
    if (!ok) return { ok: false, cancelled: true };
    const check = validateEmergencyConfirmStillValid(confirmItem, spec, {
      activeJobs: activeJobsRef.current?.jobs || [],
      airAlerts: activeJobsRef.current?.airAlerts || [],
    });
    if (!check.valid) return { ok: false, stale: true, error: check.error };
    setBusyAction("halt");
    try {
      const res = await activeJobsRef.current?.acknowledgeStop?.(job);
      if (res?.ok) void loadRecent({ silent: true });
      return res || { ok: false, error: "确认失败，请重试" };
    } finally {
      setBusyAction("");
    }
  }, [loadRecent]);

  // 3. 解除报警（照 JogSheet 写法：复查用的最新门禁不含本次 unlock 自己的忙碌态，按钮禁用态才包含）
  const otherBusy = Boolean(busyAction && busyAction !== "unlock");
  const unlockGuardRef = useRef(null);
  const unlockMachineRef = useRef("");
  const latestUnlockGuard = resolveHeadJogGuard({
    connectionForm: connectionForm || {},
    connectionStatus,
    busy: otherBusy,
    framingBusy: false,
    overlayStatus: "idle",
    activeJobs: Array.isArray(activeJobs) ? activeJobs : [],
    workingAction: "",
  });
  unlockGuardRef.current = latestUnlockGuard;

  const currentUnlockGuard = resolveHeadJogGuard({
    connectionForm: connectionForm || {},
    connectionStatus,
    busy: Boolean(busyAction),
    framingBusy: false,
    overlayStatus: "idle",
    activeJobs: Array.isArray(activeJobs) ? activeJobs : [],
    workingAction: busyAction === "unlock" ? "unlock" : "",
  });

  const headRunnerRef = useRef(null);
  if (!headRunnerRef.current) {
    headRunnerRef.current = createHeadSafeActionRunner({
      confirmFn: (message, options) => showConfirm(message, {
        ...options,
        defaultFocus: "cancel",
        priority: "emergency",
        ...(unlockMachineRef.current ? { items: [{ label: "目标机器", value: unlockMachineRef.current }] } : {}),
      }),
      postFn: (p, b) => postRef.current(p, b),
      alertFn: showAlert,
      onLog: (text, level) => emitDeviceLog("SAFE", text, level),
      onWorkingChange: (kind) => setBusyAction(kind ? "unlock" : ""),
      getLatestGuard: () => unlockGuardRef.current,
    });
  }

  const unlockAlarm = useCallback(async (item = null) => {
    unlockMachineRef.current =
      item?.machineLabel
      || formatEmergencyMachineLabel(item?.machineName, item?.target || unlockGuardRef.current?.targetLabel || "");
    const res = await headRunnerRef.current({ kind: "unlock" }, unlockGuardRef.current);
    if (!res || res.status === "cancelled") return { ok: false, cancelled: true };
    if (res.status === "ok" || res.status === "approval_required") return { ok: true };
    return { ok: false, error: res.message || "解除报警没有完成，请重试" };
  }, []);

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
    acknowledgeAirOff,
    acknowledgeHalt,
    unlockAlarm,
  };
}
