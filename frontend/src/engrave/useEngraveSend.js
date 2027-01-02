import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { getCurrentDialog, resolveDialog, showAlert, showConfirm } from "../ui/appDialog.js";
import {
  createLaunchId,
  GENERATION_UNAVAILABLE,
  isLaunchResultUnsure,
  startJobPolling,
  watchApprovedLaunch,
} from "../shared/job/approvalJobMonitor.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../shared/job/approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  dryRunChangedDuringConfirmReason,
  isDryRunEnabled,
  parseConfirmSendError,
} from "../shared/job/confirmSend.js";
import { connectionTargetKey, resolveSoftLimitSendWarning } from "../shared/device/deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../shared/engrave/drawConnection.js";
import { estopPressCount } from "../shared/job/estopBus.js";
import { canResumeJob } from "../shared/job/estopResumeState.js";
import {
  freezeLaunchedDesign,
  isRepeatDesign,
  onLaunchedDesign,
  registerLaunchedDesign,
} from "../shared/job/repeatSendGuard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import {
  runExclusive,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
  workbenchConnectionFields,
} from "../shared/engrave/workbenchParams.js";
import {
  buildSendConfirmDialogArgs,
  formatNotConnectedHint,
  isActiveOverlayStatus,
  otherActiveJobBusyReason,
  readInitialLastSentSha,
  resolveInitialSendProgress,
  resolveTargetDisplayLabel,
} from "./engraveSendHelpers.js";
import { useEngraveSendPolling } from "./engraveSendPolling.js";
import { useEngraveResumeFlow } from "./engraveSendResume.js";

export { otherActiveJobBusyReason };

/**
 * 雕刻发送、断点续雕、取消与轮询跟踪 Hook（可挂在外壳层）：
 * - 自己持有正在跑 / 待续刻的任务编号 `activeWorkflowId`，与用户正在编辑的下一件草稿解耦；
 *   正在刻 A 时准备下一件 B 的预览绝不停掉 A 的轮询或丢掉 A 的急停目标，取消 / 续刻均精准指向所属任务；
 *   A 跑完前新草稿 B 不能开刻；
 * - 只有请求正在发出（`isPreparing`）时禁止收起弹层；`running` 与“结果未知”都允许收起弹层并继续跟踪；
 * - 确认前、确认后、自动连接后各复查一次：预览未过期且未在更新、workflow_id 未变、通道与目标未变、
 *   无外部占用、未按急停；确认框开着时预览变了立即自动作废；
 * - 请求无回音（`status === 0` 或抛异常）按“结果未知”处理：绝不报失败、绝不放开重发，保留停止和急停。
 */
export function useEngraveSend({
  workflowRef,
  setWorkflow = null,
  previewStaleRef,
  previewBusyRef = null,
  currentWorkflowId = "",
  currentSignature = "",
  previewStale = false,
  dimensions = null,
  timeEstimate = null,
  material = "",
  thickness = "",
  surfaceOnlyMaterial = false,
  gcodeLineCount = 0,
  connectionFormRef,
  deviceConnectionRef,
  connectionStatusRef,
  controllerOverride = null,
  onControllerOverrideChange = null,
  activeJobs = [],
  dryRunStatus = null,
  offlineSd = false,
  verifyConnectionBeforeSend = null,
  confirmStyle = "legacy",
  onSendAccepted = null,
  onLog = null,
  postJsonFn = postJson,
  showConfirmFn = showConfirm,
  showAlertFn = showAlert,
  startJobPollingFn = startJobPolling,
} = {}) {
  const [overlayStatus, setOverlayStatus] = useState("pending");
  const [sendProgress, setSendProgress] = useState(null);
  const [pollSafetyNotice, setPollSafetyNotice] = useState("");
  const [activeWorkflowId, setActiveWorkflowId] = useState("");
  const [lastSentSha256, setLastSentSha256] = useState(readInitialLastSentSha);

  const overlayStatusRef = useRef(overlayStatus);
  const sendProgressRef = useRef(sendProgress);
  const activeWorkflowIdRef = useRef(activeWorkflowId);
  const activeWorkflowRef = useRef(null);
  const sendInFlightRef = useRef(false);
  const confirmSendFlowRef = useRef(false);
  const resumeSendFlowRef = useRef(false);
  const pollingCleanupRef = useRef(null);
  const lastLoggedPctRef = useRef(-1);
  const activeConfirmRef = useRef(null);

  const postJsonRef = useRef(postJsonFn);
  const showConfirmRef = useRef(showConfirmFn);
  const showAlertRef = useRef(showAlertFn);
  const startJobPollingRef = useRef(startJobPollingFn);

  // 最新值经 ref 读取，避免确认等待 / 自动握手异步窗口读到旧闭包
  const latestRef = useRef({});
  latestRef.current = {
    dimensions,
    timeEstimate,
    material,
    thickness,
    surfaceOnlyMaterial,
    gcodeLineCount,
    controllerOverride,
    onControllerOverrideChange,
    activeJobs,
    dryRunStatus,
    offlineSd,
    verifyConnectionBeforeSend,
    confirmStyle,
    onSendAccepted,
    onLog,
    lastSentSha256,
    currentSignature,
  };
  overlayStatusRef.current = overlayStatus;
  sendProgressRef.current = sendProgress;
  activeWorkflowIdRef.current = activeWorkflowId;
  postJsonRef.current = postJsonFn;
  showConfirmRef.current = showConfirmFn;
  showAlertRef.current = showAlertFn;
  startJobPollingRef.current = startJobPollingFn;

  useEffect(() => () => pollingCleanupRef.current?.(), []);

  // 确认框开着时若预览或输入变了，立刻作废并关闭确认框
  useEffect(() => {
    const active = activeConfirmRef.current;
    if (!active) return;
    if (
      previewStale
      || (active.workflowId && currentWorkflowId !== active.workflowId)
      || (active.signature && currentSignature !== active.signature)
    ) {
      active.invalidated = true;
      const currentDlg = getCurrentDialog();
      if (currentDlg && currentDlg.id === active.dialogId) {
        resolveDialog(currentDlg.id, false);
      }
    }
  }, [currentWorkflowId, currentSignature, previewStale]);

  const abandonedByEstop = useCallback((pressCount, action) => {
    if (estopPressCount() === pressCount) return false;
    latestRef.current.onLog?.("GATE", `已按急停，${action}已放弃`, "warn");
    return true;
  }, []);

  const blockIfConnectedElsewhere = useCallback(
    (title, action = "发送") => {
      const msg = connectedChannelMismatchReason(connectionStatusRef?.current, connectionFormRef?.current);
      if (!msg) return false;
      latestRef.current.onLog?.("GATE", `${action}被安全门禁拦截：${msg}`, "warn");
      void showAlertRef.current(msg, { title, tone: "warning" });
      return true;
    },
    [connectionFormRef, connectionStatusRef],
  );

  // 请求转成等待桌面审批后本页不再跟踪进度，但审批真正开刻时仍要登记这份图案
  const watchApproval = useCallback((design, res) => {
    watchApprovedLaunch({
      design,
      expiresAt: Number(res?.data?.result?.expires_at) || 0,
      postJsonFn: postJsonRef.current,
      startPollingFn: startJobPollingRef.current,
    });
  }, []);
  useEffect(() => onLaunchedDesign(({ gcodeSha }) => { if (gcodeSha) setLastSentSha256(gcodeSha); }), []);

  const {
    stopPolling,
    resetRunState,
    startStatusPolling,
    cancelJob,
  } = useEngraveSendPolling({
    workflowRef,
    connectionFormRef,
    overlayStatusRef,
    sendProgressRef,
    activeWorkflowIdRef,
    activeWorkflowRef,
    pollingCleanupRef,
    lastLoggedPctRef,
    latestRef,
    postJsonRef,
    showConfirmRef,
    showAlertRef,
    startJobPollingRef,
    setOverlayStatus,
    setSendProgress,
    setPollSafetyNotice,
    setActiveWorkflowId,
  });

  const confirmSendFlow = useCallback(async () => {
    // 正在刻上一件（或上一件结果未知）期间，新草稿可以继续编辑预览，但绝不能开刻
    if (isActiveOverlayStatus(overlayStatusRef.current)) {
      const msg = "上一件任务仍在雕刻（或结果未知待确认），请等它完成或停稳后再开始下一件。";
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${msg}`, "warn");
      void showAlertRef.current(msg, { title: "激光机正在运行", tone: "warning" });
      return false;
    }
    const otherJobReasonBeforeConfirm = otherActiveJobBusyReason(latestRef.current.activeJobs, {
      activeWorkflowId: activeWorkflowIdRef.current,
      isJobActive: false,
    });
    if (otherJobReasonBeforeConfirm) {
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${otherJobReasonBeforeConfirm}`, "warn");
      void showAlertRef.current(otherJobReasonBeforeConfirm, { title: "激光机正在运行", tone: "warning" });
      return false;
    }

    const currentWorkflow = workflowRef?.current;
    if (!currentWorkflow?.workflow_id) {
      void showAlertRef.current("请先计算加工轨迹，预览并确认加工参数后方可发送", { title: "尚未生成预览", tone: "warning" });
      return false;
    }
    if (previewBusyRef?.current || previewStaleRef?.current) {
      void showAlertRef.current(
        "内容、材料或参数已修改，当前预览仍在更新或仍是上一轮旧刀路！请等待新预览落地后再开始雕刻。",
        { title: "预览已过期 · 已拦截旧刀路", tone: "warning" },
      );
      return false;
    }

    const pressCount = estopPressCount();
    const expectedWorkflowId = currentWorkflow.workflow_id;
    let workflowForPrompt = currentWorkflow;
    if (
      currentWorkflow?.artifacts?.gcode_materializing
      && !(currentWorkflow.confirmation_snapshot?.gcode_sha256 || currentWorkflow.artifacts?.gcode_sha256)
    ) {
      try {
        for (let attempt = 0; attempt < 20; attempt += 1) {
          const statusRes = await postJsonRef.current("/api/workflow", {
            action: "status",
            workflow_id: expectedWorkflowId,
          });
          if (
            previewBusyRef?.current
            || previewStaleRef?.current
            || workflowRef?.current?.workflow_id !== expectedWorkflowId
          ) {
            latestRef.current.onLog?.("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            void showAlertRef.current("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return false;
          }
          if (statusRes?.ok && statusRes.data?.success && statusRes.data.result?.workflow_id === expectedWorkflowId) {
            workflowForPrompt = statusRes.data.result;
            setWorkflow?.(workflowForPrompt);
            const readySha =
              workflowForPrompt.confirmation_snapshot?.gcode_sha256 || workflowForPrompt.artifacts?.gcode_sha256;
            if (!workflowForPrompt.artifacts?.gcode_materializing || readySha) {
              break;
            }
          } else {
            break;
          }
          await new Promise((resolve) => setTimeout(resolve, 50));
          if (
            previewBusyRef?.current
            || previewStaleRef?.current
            || workflowRef?.current?.workflow_id !== expectedWorkflowId
          ) {
            latestRef.current.onLog?.("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            void showAlertRef.current("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return false;
          }
        }
      } catch {
        // 状态刷新失败不阻断，后续 confirm_send 仍由后端阻塞等待落盘并复核物理 SHA-256
      }
      if (
        previewBusyRef?.current
        || previewStaleRef?.current
        || workflowRef?.current?.workflow_id !== expectedWorkflowId
      ) {
        latestRef.current.onLog?.("GATE", "确认前参数或预览已变更，已拦截旧刀路发送", "warn");
        void showAlertRef.current("确认前内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
          title: "预览已过期 · 已拦截旧刀路",
          tone: "warning",
        });
        return false;
      }
    }

    if (abandonedByEstop(pressCount, "本次发送")) return false;
    if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) return false;
    if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef?.current);
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${reason}`, "warn");
      void showAlertRef.current(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
      return false;
    }

    // 确认框显示的目标、软限位提示与确认后复核用的目标取自同一时刻最新值
    const liveForm = connectionFormRef?.current;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef?.current);
    const resolvedTargetLabel = resolveTargetDisplayLabel(liveForm, targetName);
    const snap = latestRef.current;
    const dryRunAtConfirm = isDryRunEnabled(snap.dryRunStatus);
    const useOfflineSd = Boolean(snap.offlineSd && liveForm?.connection_mode === "network");

    const design = freezeLaunchedDesign({ workflowId: expectedWorkflowId, record: workflowForPrompt });
    const needsRepeat = () => isRepeatDesign(design, latestRef.current.lastSentSha256);
    const forceRepeat = needsRepeat();
    const confirmArgs = buildSendConfirmDialogArgs({
      confirmStyle: snap.confirmStyle,
      workflowForPrompt,
      material: snap.material,
      thickness: snap.thickness,
      surfaceOnlyMaterial: snap.surfaceOnlyMaterial,
      resolvedTargetLabel,
      dimensions: snap.dimensions,
      timeEstimate: snap.timeEstimate,
      lastSentSha256: snap.lastSentSha256,
      forceRepeat,
      safetyWarning,
      controllerOverride: snap.controllerOverride,
      dryRunStatus: snap.dryRunStatus,
      useOfflineSd,
    });

    const token = {
      workflowId: expectedWorkflowId,
      signature: snap.currentSignature,
      dialogId: null,
      invalidated: false,
    };
    activeConfirmRef.current = token;
    const confirmPromise = showConfirmRef.current(confirmArgs.message, confirmArgs.options);
    const opened = getCurrentDialog();
    if (opened) token.dialogId = opened.id;

    let confirmed = false;
    try {
      confirmed = Boolean(await confirmPromise);
    } finally {
      if (activeConfirmRef.current === token) activeConfirmRef.current = null;
    }
    if (token.invalidated) {
      if (abandonedByEstop(pressCount, "本次发送")) return false;
      latestRef.current.onLog?.("DISPATCH", "确认期间预览已变动，本次确认已作废", "info");
      void showAlertRef.current("内容或参数刚更新，机器没有启动。请看一眼新预览，再点一次「开始雕刻」。", {
        title: "这次没有开刻",
        tone: "warning",
      });
      return false;
    }
    if (!confirmed) {
      latestRef.current.onLog?.("DISPATCH", "已取消本次开刻确认，机器未启动", "info");
      return false;
    }

    const launchId = await createLaunchId();
    if (!launchId) {
      void showAlertRef.current(GENERATION_UNAVAILABLE, { tone: "warning" });
      return false;
    }
    if (abandonedByEstop(pressCount, "本次发送")) return false;
    if (isActiveOverlayStatus(overlayStatusRef.current)) return false;
    const dryRunMismatchAfterConfirm = dryRunChangedDuringConfirmReason(
      dryRunAtConfirm,
      latestRef.current.dryRunStatus,
    );
    if (dryRunMismatchAfterConfirm) {
      latestRef.current.onLog?.("GATE", dryRunMismatchAfterConfirm, "warn");
      void showAlertRef.current(dryRunMismatchAfterConfirm, {
        title: "空跑状态已变化 · 拦截发送",
        tone: "warning",
      });
      return false;
    }
    if (
      previewBusyRef?.current
      || previewStaleRef?.current
      || workflowRef?.current?.workflow_id !== expectedWorkflowId
    ) {
      latestRef.current.onLog?.("GATE", "确认期间参数或预览已变更，已拦截旧刀路发送", "warn");
      void showAlertRef.current("确认期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
        title: "预览已过期 · 已拦截旧刀路",
        tone: "warning",
      });
      return false;
    }

    if (sendInFlightRef.current) return false;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatusRef.current;
    // 确认后立刻锁入 preparing，消除自动握手期间按钮仍可重复点击导致的双发窗口
    overlayStatusRef.current = "preparing";
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef?.current;
      if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        return false;
      }
      if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", "确认期间连接目标已变更，已拦截发送", "warn");
        void showAlertRef.current("确认期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
          title: "目标设备已变更 · 拦截发送",
          tone: "warning",
        });
        return false;
      }
      let isConnected = connectionStatusRef?.current?.connected;
      if (!isConnected && typeof latestRef.current.verifyConnectionBeforeSend === "function") {
        latestRef.current.onLog?.("GATE", "检测到硬件尚未握手，正在自动执行快速握手校验...", "info");
        isConnected = await latestRef.current.verifyConnectionBeforeSend();
        if (abandonedByEstop(pressCount, "本次发送")) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (
          previewBusyRef?.current
          || previewStaleRef?.current
          || workflowRef?.current?.workflow_id !== expectedWorkflowId
        ) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间参数或预览已变更，已拦截旧刀路发送", "warn");
          void showAlertRef.current("自动握手期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
            title: "预览已过期 · 已拦截旧刀路",
            tone: "warning",
          });
          return false;
        }
        if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间连接目标已变更，已拦截发送", "warn");
          void showAlertRef.current("握手校验期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
            title: "目标设备已变更 · 拦截发送",
            tone: "warning",
          });
          return false;
        }
        const dryRunMismatchAfterConnect = dryRunChangedDuringConfirmReason(
          dryRunAtConfirm,
          latestRef.current.dryRunStatus,
        );
        if (dryRunMismatchAfterConnect) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", dryRunMismatchAfterConnect, "warn");
          void showAlertRef.current(dryRunMismatchAfterConnect, {
            title: "空跑状态已变化 · 拦截发送",
            tone: "warning",
          });
          return false;
        }
      }

      if (!isConnected) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        const hint = formatNotConnectedHint(connectionFormRef?.current);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${hint}`, "error");
        void showAlertRef.current(hint, { title: "发送失败 · 设备未连接", tone: "error", confirmText: "知道了" });
        return false;
      }
      if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef?.current);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${reason}`, "warn");
        void showAlertRef.current(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
        return false;
      }
      const otherJobReasonAfterConnect = otherActiveJobBusyReason(latestRef.current.activeJobs, {
        activeWorkflowId: activeWorkflowIdRef.current,
        isJobActive: false,
      });
      if (otherJobReasonAfterConnect) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${otherJobReasonAfterConnect}`, "warn");
        void showAlertRef.current(otherJobReasonAfterConnect, { title: "激光机正在运行", tone: "warning", confirmText: "知道了" });
        return false;
      }

      if (!forceRepeat && needsRepeat()) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        void showAlertRef.current("确认期间同一图案已登记，请重新确认换料或挪位置。", { tone: "warning" });
        return false;
      }
      lastLoggedPctRef.current = -1;
      latestRef.current.onLog?.("DISPATCH", "安全门禁校验通过，开始逐行下发加工指令...", "info");

      const liveDeviceConnection = deviceConnectionRef?.current;
      const sendExtras = {
        launch_id: launchId,
        ...(useOfflineSd ? { offline_sd: true } : {}),
        ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
      };
      const payload = buildConfirmSendPayload(
        expectedWorkflowId,
        workbenchConnectionFields(liveDeviceConnection),
        sendExtras,
      );
      // 开刻新任务前清空上一件残留的进度、断点与状态提示，防止失败或结果未知时把上一件断点串给新任务
      sendProgressRef.current = null;
      setSendProgress(null);
      setPollSafetyNotice("");
      activeWorkflowIdRef.current = expectedWorkflowId;
      activeWorkflowRef.current = workflowForPrompt;
      setActiveWorkflowId(expectedWorkflowId);
      design.launchId = launchId;

      try {
        const res = await postJsonRef.current("/api/workflow", payload);
        if (isApprovalRequiredResponse(res)) {
          activeWorkflowIdRef.current = "";
          activeWorkflowRef.current = null;
          setActiveWorkflowId("");
          const msg = approvalPendingMessage(res, "开始雕刻");
          overlayStatusRef.current = "pending";
          setOverlayStatus("pending");
          latestRef.current.onLog?.("DISPATCH", msg, "warn");
          void showAlertRef.current(msg, { title: "等待桌面审批", tone: "info" });
          watchApproval(design, res);
          return false;
        }
        if (res?.ok && res.data?.success) {
          registerLaunchedDesign(design, res.data.result);
          const sr = res.data.result?.send_result || {};
          const { total, initialProgress } = resolveInitialSendProgress(sr, latestRef.current.gcodeLineCount);
          setSendProgress(initialProgress);
          if (Array.isArray(initialProgress.warnings)) {
            for (const warn of initialProgress.warnings) {
              latestRef.current.onLog?.("GATE", warn, "warn");
            }
          }
          latestRef.current.onLog?.("STREAM", `进度同步: 0% (0 / ${total} 行)`, "info");
          overlayStatusRef.current = "running";
          setOverlayStatus("running");
          startStatusPolling(expectedWorkflowId, initialProgress, { launchId, design, awaitingLaunch: false });
          latestRef.current.onSendAccepted?.(res.data.result);
          return true;
        }
        if (isLaunchResultUnsure(res)) {
          // 请求没有回音：按“结果未知”处理，绝不报失败、不放开重发，保留停止与急停绑定，并允许收起弹层
          const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
          const unknownProgress = sendProgressForUnknownResult(null, latestRef.current.gcodeLineCount, canonicalTarget);
          sendProgressRef.current = unknownProgress;
          setSendProgress(unknownProgress);
          const warn = "状态未知：发送请求断连或超时，后端可能已开始加工，正在按启动编号核实，请勿重复发送；必要时请按急停。";
          overlayStatusRef.current = "running";
          setOverlayStatus("running");
          setPollSafetyNotice(warn);
          latestRef.current.onLog?.("DISPATCH", warn, "warn");
          void showAlertRef.current(warn, { title: "发送结果未知 · 禁止盲目重发", tone: "warning" });
          startStatusPolling(expectedWorkflowId, unknownProgress, { launchId, design, awaitingLaunch: true });
          return false;
        }

        const sendError = parseConfirmSendError(res, "发送门禁拦截或连接失败");
        const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
        if (isMachineMismatch) {
          activeWorkflowIdRef.current = "";
          activeWorkflowRef.current = null;
          setActiveWorkflowId("");
        }
        const nextStatus = isMachineMismatch ? "pending" : "failed";
        overlayStatusRef.current = nextStatus;
        setOverlayStatus(nextStatus);
        latestRef.current.onLog?.("DISPATCH", sendError.message, isMachineMismatch ? "warn" : "error");
        void showAlertRef.current(sendError.message, {
          title: sendError.title,
          tone: isMachineMismatch ? "warning" : "error",
        });
        return false;
      } catch (e) {
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        const unknownProgress = sendProgressForUnknownResult(null, latestRef.current.gcodeLineCount, canonicalTarget);
        sendProgressRef.current = unknownProgress;
        setSendProgress(unknownProgress);
        const warn = `状态未知：发送网络异常（${e.message}），后端可能已启动任务，正在按启动编号核实，请勿重复发送。`;
        overlayStatusRef.current = "running";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        latestRef.current.onLog?.("DISPATCH", warn, "warn");
        startStatusPolling(expectedWorkflowId, unknownProgress, { launchId, design, awaitingLaunch: true });
        return false;
      }
    } finally {
      sendInFlightRef.current = false;
    }
  }, [
    abandonedByEstop,
    blockIfConnectedElsewhere,
    connectionFormRef,
    connectionStatusRef,
    deviceConnectionRef,
    previewBusyRef,
    previewStaleRef,
    setWorkflow,
    startStatusPolling,
    watchApproval,
    workflowRef,
  ]);

  const startSend = useCallback(() => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(confirmSendFlowRef, confirmSendFlow);
  }, [confirmSendFlow]);

  const { resumeSend } = useEngraveResumeFlow({
    workflowRef,
    previewBusyRef,
    previewStaleRef,
    connectionFormRef,
    deviceConnectionRef,
    connectionStatusRef,
    overlayStatusRef,
    sendProgressRef,
    activeWorkflowIdRef,
    activeWorkflowRef,
    sendInFlightRef,
    resumeSendFlowRef,
    activeConfirmRef,
    latestRef,
    postJsonRef,
    showConfirmRef,
    showAlertRef,
    setOverlayStatus,
    setSendProgress,
    setPollSafetyNotice,
    setActiveWorkflowId,
    abandonedByEstop,
    blockIfConnectedElsewhere,
    startStatusPolling,
    watchApproval,
  });

  const isPreparing = overlayStatus === "preparing";
  const isJobActive = isActiveOverlayStatus(overlayStatus);
  const canResume =
    Boolean(activeWorkflowId)
    && canResumeJob(sendProgress, overlayStatus, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined);
  const canResumeCurrentDraft = Boolean(currentWorkflowId && activeWorkflowId === currentWorkflowId && canResume);

  return {
    activeWorkflowId,
    isPreparing,
    isJobActive,
    overlayStatus,
    setOverlayStatus,
    sendProgress,
    setSendProgress,
    pollSafetyNotice,
    setPollSafetyNotice,
    canResume,
    canResumeCurrentDraft,
    startSend,
    resumeSend,
    cancelJob,
    stopPolling,
    lastSentSha256,
    setLastSentSha256,
    resetRunState,
  };
}
