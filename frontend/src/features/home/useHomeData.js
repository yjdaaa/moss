import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../appDialog.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../../approvalState.js";
import { trackInFlight } from "../../app/inFlightTargets.js";
import { emitDeviceLog } from "../../deviceConnection.js";
import { drawConnectionPayload, drawTargetLabel } from "../../drawConnection.js";
import { estopPressCount, onEstopPressed } from "../../estopBus.js";
import {
  canResumeJob,
  getDryRunResumeBlockedMessage,
  sendProgressFromResult,
} from "../../estopResumeState.js";
import { estopTargetArgs } from "../../globalEstop.js";
import { createHeadSafeActionRunner, resolveHeadJogGuard } from "../../registrationState.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { runExclusive, workbenchResumeSendPrompt } from "../../workbenchParams.js";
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
  const connStatusRef = useRef(connectionStatus);
  connStatusRef.current = connectionStatus;
  const connFormRef = useRef(connectionForm);
  connFormRef.current = connectionForm;
  const dryRunRef = useRef(dryRunStatus);
  dryRunRef.current = dryRunStatus;
  const activeJobsRef = useRef(activeJobsState);
  activeJobsRef.current = activeJobsState;
  const resumeFlowRef = useRef(false);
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

  // 1. 确认手动关气泵（经确认弹窗 + 后端 /api/jobs/acknowledge-stop）
  const acknowledgeAirOff = useCallback(async (alert) => {
    if (!alert?.jobId) return;
    const ok = await showConfirm("请确认已经在机器旁手动关掉了气泵。", {
      title: "确认已关闭气泵？",
      tone: "warning",
      confirmText: "我已关闭气泵",
      cancelText: "取消",
    });
    if (!ok) return;
    setBusyAction("air-off");
    try {
      await activeJobsRef.current?.acknowledgeAirOff?.(alert);
    } finally {
      setBusyAction("");
    }
  }, []);

  // 2. 急停 / 停机未确认 → 确认停稳（经确认弹窗 + 后端 /api/jobs/acknowledge-stop）
  const acknowledgeHalt = useCallback(async (job) => {
    if (!job?.jobId) return;
    const ok = await showConfirm(
      "请确认已经在机器旁检查过：激光已熄灭、激光头已完全停稳，再移除停机提醒。",
      {
        title: "确认设备已停稳？",
        tone: "warning",
        confirmText: "已经停稳",
        cancelText: "取消",
      },
    );
    if (!ok) return;
    setBusyAction("halt");
    try {
      await activeJobsRef.current?.acknowledgeStop?.(job);
      void loadRecent({ silent: true });
    } finally {
      setBusyAction("");
    }
  }, [loadRecent]);

  // 3. 解除报警（复用现有 registrationState::createHeadSafeActionRunner 的确认框与门禁）
  const unlockGuardRef = useRef(null);
  const currentUnlockGuard = resolveHeadJogGuard({
    connectionForm: connectionForm || {},
    connectionStatus,
    busy: Boolean(busyAction),
    framingBusy: false,
    overlayStatus: "idle",
    activeJobs: Array.isArray(activeJobs) ? activeJobs : [],
    workingAction: busyAction === "unlock" ? "unlock" : "",
  });
  unlockGuardRef.current = currentUnlockGuard;

  const headRunnerRef = useRef(null);
  if (!headRunnerRef.current) {
    headRunnerRef.current = createHeadSafeActionRunner({
      confirmFn: showConfirm,
      postFn: (p, b) => postRef.current(p, b),
      alertFn: showAlert,
      onLog: (text, level) => emitDeviceLog("SAFE", text, level),
      onWorkingChange: (kind) => setBusyAction(kind ? "unlock" : ""),
      getLatestGuard: () => unlockGuardRef.current,
    });
  }

  const unlockAlarm = useCallback(async () => {
    await headRunnerRef.current({ kind: "unlock" }, unlockGuardRef.current);
  }, []);

  // 4. 断点续雕（严格走现有 canResumeJob、外部占用检查、workbenchResumeSendPrompt 二次确认、急停作废复核与在途急停登记）
  const resumeWork = useCallback(async (work) => {
    const wf = work?.workflow;
    if (!wf?.workflow_id) return;
    await runExclusive(resumeFlowRef, async () => {
      const dryRunOn = Boolean(dryRunRef.current?.enabled);
      const progress = sendProgressFromResult(wf.send_result);
      const dryBlocked = getDryRunResumeBlockedMessage(progress, wf.status, dryRunOn);
      if (dryBlocked) {
        await showAlert(dryBlocked, { title: "无法接着刻", tone: "warning" });
        return;
      }
      if (!canResumeJob(progress, wf.status, dryRunOn)) {
        await showAlert("这个任务没有可用的断点记录，请点「从头刻」重新生成预览。", {
          title: "无法接着刻",
          tone: "warning",
        });
        return;
      }
      const curStatus = connStatusRef.current;
      const curJobs = activeJobsRef.current?.jobs || [];
      if (isExternalMachineBusy(curStatus, curJobs.length > 0)) {
        await showAlert(externalMachineBusyReason(curStatus), { title: "机器忙碌中", tone: "warning" });
        return;
      }
      if (!curStatus?.connected) {
        await showAlert("请先连接雕刻机，再从断点接着刻。", { title: "未连接雕刻机", tone: "warning" });
        return;
      }

      const estopBefore = estopPressCount();
      const form = connFormRef.current || {};
      const targetLabel = progress.target || drawTargetLabel(form);
      const prompt = workbenchResumeSendPrompt({
        progress,
        targetLabel,
        material: work.material,
        thickness: work.thickness,
        dryRunStatus: dryRunRef.current,
      });

      const ok = await showConfirm(prompt.message, {
        title: prompt.title,
        tone: "warning",
        danger: true,
        defaultFocus: "cancel",
        confirmText: prompt.confirmText,
        cancelText: "取消",
      });
      if (!ok) return;
      if (estopPressCount() !== estopBefore) {
        await showAlert("确认期间按下了急停，已取消续雕。", { title: "已取消续雕", tone: "warning" });
        return;
      }
      if (!connStatusRef.current?.connected) {
        await showAlert("确认期间设备已断开连接，已取消续雕。", { title: "已取消续雕", tone: "warning" });
        return;
      }

      const connPayload = drawConnectionPayload(form);
      const estopTarget = estopTargetArgs(form);
      setBusyAction("resume");
      try {
        const res = await postRef.current("/api/workflow", {
          action: "resume",
          workflow_id: wf.workflow_id,
          confirmed: true,
          ...connPayload,
        });
        if (isApprovalRequiredResponse(res)) {
          await showAlert(approvalPendingMessage(res, "断点续雕"), {
            title: "等待桌面审批",
            tone: "info",
          });
          return;
        }
        if (res?.ok && res?.data?.success) {
          trackInFlight(wf.workflow_id, estopTarget);
          void loadRecent({ silent: true });
          return;
        }
        if (res?.status === 0) {
          // 请求无回音按结果未知持续跟踪急停目标，绝不伪报失败
          trackInFlight(wf.workflow_id, estopTarget);
          await showAlert(
            "续雕请求没有收到回音，设备可能已经启动。请以现场机床状态为准，必要时立即按急停。",
            { title: "续雕状态未知", tone: "warning" },
          );
          return;
        }
        const reason =
          (typeof res?.data?.result === "string" && res.data.result)
          || res?.data?.detail?.message
          || "后端拒绝了续雕请求";
        await showAlert(reason, { title: "无法接着刻", tone: "error" });
      } finally {
        setBusyAction("");
      }
    });
  }, [loadRecent]);

  const banners = useMemo(
    () =>
      resolveHomeBanners({
        airAlerts: activeJobsState?.airAlerts || [],
        activeJobs: activeJobsState?.jobs || [],
        connectionStatus,
        recentWorks,
        latestDraft,
        dryRunEnabled: Boolean(dryRunStatus?.enabled),
        estopCount,
        justCompletedId,
        dismissedStoppedIds: dismissedStopped,
        dismissedDoneIds: dismissedDone,
        dismissedDraftIds: dismissedDraft,
      }),
    [
      activeJobsState?.airAlerts,
      activeJobsState?.jobs,
      connectionStatus,
      recentWorks,
      latestDraft,
      dryRunStatus?.enabled,
      estopCount,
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
    unlockDisabled: currentUnlockGuard.disabled,
    unlockDisabledReason: currentUnlockGuard.reason || "",
    reload: loadRecent,
    dismissStopped,
    dismissDone,
    dismissDraft,
    acknowledgeAirOff,
    acknowledgeHalt,
    unlockAlarm,
    resumeWork,
  };
}
