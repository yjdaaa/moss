import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { settleInFlight, trackInFlight } from "../app/inFlightTargets.js";
import { getCurrentDialog, resolveDialog, showAlert, showConfirm } from "../appDialog.js";
import { applyJobPoll, startJobPolling } from "../approvalJobMonitor.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../approvalState.js";
import { buildConfirmSendPayload, connectedChannelMismatchReason, parseConfirmSendError } from "../confirmSend.js";
import { connectionTargetKey, resolveSoftLimitSendWarning } from "../deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../drawConnection.js";
import { estopPressCount } from "../estopBus.js";
import { canResumeJob, getResumeStartLine, sendProgressFromResult } from "../estopResumeState.js";
import { estopTargetArgs, estopTargetFromDescription } from "../globalEstop.js";
import {
  LAST_ACCEPTED_FINGERPRINT_KEY,
  loadLastAcceptedFingerprint,
  normalizeContentFingerprint,
} from "../repeatSendGuard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import {
  readControllerOverride,
  recordControllerOverride,
  runExclusive,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
  workbenchConfirmSendPrompt,
  workbenchConnectionFields,
  workbenchResumeSendPrompt,
} from "../workbenchParams.js";
import { buildMakeConfirmDialogOptions, buildMakeResumeDialogOptions } from "./makeConfirmPrompt.js";

function readInitialLastSentSha() {
  try {
    const legacy = globalThis.localStorage?.getItem("laser-forge-last-sent-sha256") || "";
    if (legacy) return legacy;
    return loadLastAcceptedFingerprint(globalThis.localStorage) || "";
  } catch {
    return "";
  }
}

function persistLastSentSha(sha) {
  if (!sha) return;
  try {
    globalThis.localStorage?.setItem("laser-forge-last-sent-sha256", sha);
    const norm = normalizeContentFingerprint(sha);
    if (norm) globalThis.localStorage?.setItem(LAST_ACCEPTED_FINGERPRINT_KEY, norm);
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

/**
 * 雕刻发送、断点续雕、取消与轮询跟踪 Hook（可挂在外壳层）：
 * - 开刻后即便创作弹层收起卸载，只要本 hook 挂在外壳层（并同步登记 `inFlightTargets`），
 *   发送跟踪、状态轮询与急停目标都完整保留；
 * - 确认前、确认后、自动连接后各复查一次：预览未过期且未在更新、workflow_id 未变、通道与目标未变、
 *   无外部占用、未按急停；
 * - 确认框开着时预览变了立即自动作废；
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
  dryRunStatus = null,
  offlineSd = false,
  verifyConnectionBeforeSend = null,
  confirmStyle = "legacy",
  onSendAccepted = null,
  onLog = null,
  postJsonFn = postJson,
  showConfirmFn = showConfirm,
  showAlertFn = showAlert,
  trackInFlightFn = trackInFlight,
  settleInFlightFn = settleInFlight,
  startJobPollingFn = startJobPolling,
} = {}) {
  const [overlayStatus, setOverlayStatus] = useState("pending");
  const [sendProgress, setSendProgress] = useState(null);
  const [pollSafetyNotice, setPollSafetyNotice] = useState("");
  const [lastSentSha256, setLastSentSha256] = useState(readInitialLastSentSha);

  const overlayStatusRef = useRef(overlayStatus);
  const sendProgressRef = useRef(sendProgress);
  const sendInFlightRef = useRef(false);
  const confirmSendFlowRef = useRef(false);
  const resumeSendFlowRef = useRef(false);
  const pollingCleanupRef = useRef(null);
  const lastLoggedPctRef = useRef(-1);
  const activeConfirmRef = useRef(null);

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

  const stopPolling = useCallback(() => {
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
  }, []);

  const resetRunState = useCallback(() => {
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
    setOverlayStatus("pending");
    setSendProgress(null);
    setPollSafetyNotice("");
  }, []);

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
      void showAlertFn(msg, { title, tone: "warning" });
      return true;
    },
    [connectionFormRef, connectionStatusRef, showAlertFn],
  );

  // 查询失败保留最后已知任务状态，绝不撤掉停止与急停控制
  const startStatusPolling = useCallback(
    (workflowId, initialProgress = sendProgressRef.current) => {
      pollingCleanupRef.current?.();
      let state = { id: workflowId, kind: "workflow", status: "sending", progress: initialProgress };
      const stop = startJobPollingFn(
        (signal) => postJsonFn("/api/workflow", { action: "status", workflow_id: workflowId }, { signal }),
        (res) => {
          state = applyJobPoll(state, workflowId, "workflow", res);
          if (state.connectionLost) {
            setPollSafetyNotice("状态未知：无法查询设备，机器可能仍在运行。正在重试，请保留急停并到现场确认。");
            if (state.pollFailures === 1) {
              latestRef.current.onLog?.("POLL", "设备状态暂时未知，继续查询；不把通信异常当作停机", "warn");
            }
            return;
          }
          setPollSafetyNotice((notice) => (notice.startsWith("状态未知") ? "" : notice));
          const sr = res?.data?.result?.send_result || {};
          if (sr.last_status_report) {
            const target = sr.target || state.progress?.target || connectionFormRef?.current;
            recordControllerOverride(target, sr.last_status_report);
            latestRef.current.onControllerOverrideChange?.(readControllerOverride(connectionFormRef?.current));
          }
          const fromSr = sendProgressFromResult(sr);
          if (fromSr && fromSr.total > 0) {
            setSendProgress((prev) => ({
              ...fromSr,
              ...(!fromSr.warnings?.length && prev?.warnings?.length ? { warnings: prev.warnings } : {}),
              ...(!fromSr.last_status_report && prev?.last_status_report
                ? { last_status_report: prev.last_status_report }
                : {}),
            }));
            const pct = Math.min(100, Math.round((fromSr.sent / fromSr.total) * 100));
            if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
              lastLoggedPctRef.current = pct;
              latestRef.current.onLog?.("STREAM", `进度同步: ${pct}% (${fromSr.sent} 行)`, "info");
            }
          } else if (state.progress) {
            setSendProgress((prev) => ({
              ...state.progress,
              target: sr.target || prev?.target || "",
              phase: sr.phase,
              ...(sr.last_status_report || prev?.last_status_report
                ? { last_status_report: sr.last_status_report || prev?.last_status_report }
                : {}),
            }));
            const pct = Math.min(100, Math.round((state.progress.sent / state.progress.total) * 100));
            if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
              lastLoggedPctRef.current = pct;
              latestRef.current.onLog?.("STREAM", `进度同步: ${pct}% (${state.progress.sent} 行)`, "info");
            }
          }
          setOverlayStatus(state.status);
          if (TERMINAL_STATUSES.has(state.status)) {
            stop();
            settleInFlightFn(workflowId);
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            if (state.status === "completed") {
              latestRef.current.onLog?.(
                "SUCCESS",
                `[成功] ${sr.total_lines || state.progress?.total || 0} 行已确认，控制器完成状态已核验`,
                "ok",
              );
            } else {
              latestRef.current.onLog?.(
                "TERMINAL",
                `任务记录为 ${state.status}：${sr.error || "请到设备旁确认实际状态"}`,
                "warn",
              );
            }
          }
        },
      );
      pollingCleanupRef.current = stop;
    },
    [connectionFormRef, postJsonFn, settleInFlightFn, startJobPollingFn],
  );

  const confirmSendFlow = useCallback(async () => {
    const currentWorkflow = workflowRef?.current;
    if (!currentWorkflow?.workflow_id) {
      void showAlertFn("请先计算加工轨迹，预览并确认加工参数后方可发送", { title: "尚未生成预览", tone: "warning" });
      return false;
    }
    if (previewBusyRef?.current || previewStaleRef?.current) {
      void showAlertFn(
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
          const statusRes = await postJsonFn("/api/workflow", {
            action: "status",
            workflow_id: expectedWorkflowId,
          });
          if (
            previewBusyRef?.current
            || previewStaleRef?.current
            || workflowRef?.current?.workflow_id !== expectedWorkflowId
          ) {
            latestRef.current.onLog?.("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            void showAlertFn("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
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
            void showAlertFn("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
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
        void showAlertFn("确认前内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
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
      void showAlertFn(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
      return false;
    }

    // 确认框显示的目标、软限位提示与确认后复核用的目标取自同一时刻最新值
    const liveForm = connectionFormRef?.current;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef?.current);
    const resolvedTargetLabel =
      targetName
      || (liveForm?.connection_mode === "serial"
        ? liveForm.port || "未选串口"
        : `${liveForm?.network_host || "未填 IP"}:${liveForm?.network_telnet_port}`);
    const snap = latestRef.current;
    const useOfflineSd = Boolean(snap.offlineSd && liveForm?.connection_mode === "network");

    const prompt =
      snap.confirmStyle === "sheet"
        ? buildMakeConfirmDialogOptions({
            workflow: workflowForPrompt,
            material: snap.material,
            thickness: snap.thickness,
            surfaceOnly: snap.surfaceOnlyMaterial,
            targetLabel: resolvedTargetLabel,
            dimensions: snap.dimensions,
            timeEstimate: snap.timeEstimate,
            lastSentSha256: snap.lastSentSha256,
            safetyWarning,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
            offlineSd: useOfflineSd,
          })
        : workbenchConfirmSendPrompt({
            workflow: workflowForPrompt,
            material: snap.material,
            thickness: snap.thickness,
            targetLabel: resolvedTargetLabel,
            dimensions: snap.dimensions,
            lastSentSha256: snap.lastSentSha256,
            safetyWarning,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
          });

    const token = {
      workflowId: expectedWorkflowId,
      signature: snap.currentSignature,
      dialogId: null,
      invalidated: false,
    };
    activeConfirmRef.current = token;
    const confirmPromise =
      snap.confirmStyle === "sheet"
        ? showConfirmFn(prompt.message, prompt)
        : showConfirmFn(prompt.message, {
            title: prompt.title,
            tone: "warning",
            danger: prompt.danger,
            confirmText: prompt.confirmText,
            cancelText: "取消",
            origin: prompt.origin,
            defaultFocus: "cancel",
          });
    const opened = getCurrentDialog();
    if (opened) token.dialogId = opened.id;

    let confirmed = false;
    try {
      confirmed = Boolean(await confirmPromise);
    } finally {
      if (activeConfirmRef.current === token) activeConfirmRef.current = null;
    }
    if (!confirmed || token.invalidated) {
      latestRef.current.onLog?.(
        "DISPATCH",
        token.invalidated ? "确认期间预览已变动，本次确认已作废" : "已取消本次开刻确认，机器未启动",
        "info",
      );
      return false;
    }

    if (abandonedByEstop(pressCount, "本次发送")) return false;
    if (
      previewBusyRef?.current
      || previewStaleRef?.current
      || workflowRef?.current?.workflow_id !== expectedWorkflowId
    ) {
      latestRef.current.onLog?.("GATE", "确认期间参数或预览已变更，已拦截旧刀路发送", "warn");
      void showAlertFn("确认期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
        title: "预览已过期 · 已拦截旧刀路",
        tone: "warning",
      });
      return false;
    }

    if (sendInFlightRef.current) return false;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatusRef.current;
    // 确认后立刻锁入 preparing，消除自动握手期间按钮仍可重复点击导致的双发窗口
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef?.current;
      if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
        setOverlayStatus(prevOverlayStatus);
        return false;
      }
      if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", "确认期间连接目标已变更，已拦截发送", "warn");
        void showAlertFn("确认期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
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
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (
          previewBusyRef?.current
          || previewStaleRef?.current
          || workflowRef?.current?.workflow_id !== expectedWorkflowId
        ) {
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间参数或预览已变更，已拦截旧刀路发送", "warn");
          void showAlertFn("自动握手期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
            title: "预览已过期 · 已拦截旧刀路",
            tone: "warning",
          });
          return false;
        }
        if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间连接目标已变更，已拦截发送", "warn");
          void showAlertFn("握手校验期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
            title: "目标设备已变更 · 拦截发送",
            tone: "warning",
          });
          return false;
        }
      }

      if (!isConnected) {
        setOverlayStatus(prevOverlayStatus);
        const curForm = connectionFormRef?.current;
        const hint =
          curForm?.connection_mode === "serial"
            ? `未检测到有效串口连接（当前串口: ${curForm.port || "未选择"}）。请确保 USB 数据线已插入且驱动正常！`
            : `未检测到网络控制器连接（当前设备: ${curForm?.network_host || "未填写 IP"}:${curForm?.network_telnet_port}）。请确保控制器已开机且局域网可达！`;
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${hint}`, "error");
        void showAlertFn(hint, { title: "发送失败 · 设备未连接", tone: "error", confirmText: "知道了" });
        return false;
      }
      if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef?.current);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${reason}`, "warn");
        void showAlertFn(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
        return false;
      }

      lastLoggedPctRef.current = -1;
      latestRef.current.onLog?.("DISPATCH", "安全门禁校验通过，开始逐行下发加工指令...", "info");

      const liveDeviceConnection = deviceConnectionRef?.current;
      const payload = buildConfirmSendPayload(
        expectedWorkflowId,
        workbenchConnectionFields(liveDeviceConnection),
        useOfflineSd ? { offline_sd: true } : null,
      );
      trackInFlightFn(expectedWorkflowId, estopTargetArgs(connectionFormRef?.current));

      const res = await postJsonFn("/api/workflow", payload);
      if (isApprovalRequiredResponse(res)) {
        settleInFlightFn(expectedWorkflowId);
        const msg = approvalPendingMessage(res, "开始雕刻");
        setOverlayStatus("pending");
        latestRef.current.onLog?.("DISPATCH", msg, "warn");
        void showAlertFn(msg, { title: "等待桌面审批", tone: "info" });
        return false;
      }
      if (res?.ok && res.data?.success) {
        const confirmedSha =
          prompt.sha256
          || res.data.result?.confirmation_snapshot?.gcode_sha256
          || res.data.result?.artifacts?.gcode_sha256
          || "";
        if (confirmedSha) {
          setLastSentSha256(confirmedSha);
          persistLastSentSha(confirmedSha);
        }
        const sr = res.data.result?.send_result || {};
        const resolvedTarget = estopTargetFromDescription(sr.target);
        if (resolvedTarget) trackInFlightFn(expectedWorkflowId, resolvedTarget);
        const total = sr.total_lines || latestRef.current.gcodeLineCount;
        const parsedProgress = sendProgressFromResult(sr);
        const initialProgress = parsedProgress
          ? { ...parsedProgress, sent: 0, total }
          : { sent: 0, total, target: sr.target || "" };
        setSendProgress(initialProgress);
        if (Array.isArray(initialProgress.warnings)) {
          for (const warn of initialProgress.warnings) {
            latestRef.current.onLog?.("GATE", warn, "warn");
          }
        }
        latestRef.current.onLog?.("STREAM", `进度同步: 0% (0 / ${total} 行)`, "info");
        setOverlayStatus("running");
        startStatusPolling(expectedWorkflowId, initialProgress);
        latestRef.current.onSendAccepted?.(res.data.result);
        return true;
      }
      if (res?.status === 0) {
        // 请求没有回音：按“结果未知”处理，绝不报失败、不放开重发，保留停止与急停绑定
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        setSendProgress((prev) => sendProgressForUnknownResult(prev, latestRef.current.gcodeLineCount, canonicalTarget));
        const warn = "发送请求断连或超时，后端可能已开始加工，正在持续查询原任务状态，请勿重复发送；必要时请按急停。";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        latestRef.current.onLog?.("DISPATCH", warn, "warn");
        void showAlertFn(warn, { title: "发送结果未知 · 禁止盲目重发", tone: "warning" });
        startStatusPolling(expectedWorkflowId);
        return false;
      }

      settleInFlightFn(expectedWorkflowId);
      const sendError = parseConfirmSendError(res, "发送门禁拦截或连接失败");
      const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
      setOverlayStatus(isMachineMismatch ? "pending" : "failed");
      latestRef.current.onLog?.("DISPATCH", sendError.message, isMachineMismatch ? "warn" : "error");
      void showAlertFn(sendError.message, {
        title: sendError.title,
        tone: isMachineMismatch ? "warning" : "error",
      });
      return false;
    } catch (e) {
      const deviceConnection = deviceConnectionRef?.current;
      const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
      setSendProgress((prev) => sendProgressForUnknownResult(prev, latestRef.current.gcodeLineCount, canonicalTarget));
      const warn = `发送网络异常（${e.message}），后端可能已启动任务，正在查询原任务状态，请勿重复发送。`;
      setOverlayStatus("running");
      setPollSafetyNotice(warn);
      latestRef.current.onLog?.("DISPATCH", warn, "warn");
      startStatusPolling(expectedWorkflowId);
      return false;
    } finally {
      sendInFlightRef.current = false;
    }
  }, [
    abandonedByEstop,
    blockIfConnectedElsewhere,
    connectionFormRef,
    connectionStatusRef,
    deviceConnectionRef,
    postJsonFn,
    previewBusyRef,
    previewStaleRef,
    setWorkflow,
    settleInFlightFn,
    showAlertFn,
    showConfirmFn,
    startStatusPolling,
    trackInFlightFn,
    workflowRef,
  ]);

  const startSend = useCallback(() => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(confirmSendFlowRef, confirmSendFlow);
  }, [confirmSendFlow]);

  const resumeSendFlow = useCallback(async () => {
    const currentWorkflow = workflowRef?.current;
    if (!currentWorkflow?.workflow_id) return false;
    if (previewBusyRef?.current || previewStaleRef?.current) {
      latestRef.current.onLog?.("GATE", "参数已改动，当前中断任务已过期，禁止带新参数续雕旧刀路", "warn");
      void showAlertFn(
        "输入或工艺参数已修改，禁止在旧刀路上直接断点续雕！请重新生成轨迹或还原参数。",
        { title: "参数已变更 · 拦截续雕", tone: "warning" },
      );
      return false;
    }
    const pressCount = estopPressCount();
    const dryRunFlag = latestRef.current.dryRunStatus ? Boolean(latestRef.current.dryRunStatus.enabled) : undefined;
    if (!canResumeJob(sendProgressRef.current, overlayStatusRef.current, dryRunFlag)) return false;

    if (blockIfConnectedElsewhere("断点续雕失败 · 所选通道未连接")) return false;
    if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef?.current);
      latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
      void showAlertFn(reason, { title: "断点续雕失败 · 激光机正在运行", tone: "warning" });
      return false;
    }

    const expectedWorkflowId = currentWorkflow.workflow_id;
    const liveForm = connectionFormRef?.current;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const startLine = getResumeStartLine(sendProgressRef.current);
    const totalLines = sendProgressRef.current?.total || 0;
    const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef?.current);
    const resolvedTargetLabel =
      targetName
      || (liveForm?.connection_mode === "serial"
        ? liveForm.port || "未选串口"
        : `${liveForm?.network_host || "未填 IP"}:${liveForm?.network_telnet_port}`);
    const snap = latestRef.current;

    const resumePrompt =
      snap.confirmStyle === "sheet"
        ? buildMakeResumeDialogOptions({
            workflow: currentWorkflow,
            material: snap.material,
            thickness: snap.thickness,
            surfaceOnly: snap.surfaceOnlyMaterial,
            targetLabel: resolvedTargetLabel,
            startLine,
            totalLines,
            safetyWarning,
            sendWarnings: sendProgressRef.current?.warnings,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
          })
        : workbenchResumeSendPrompt({
            workflow: currentWorkflow,
            material: snap.material,
            thickness: snap.thickness,
            targetLabel: resolvedTargetLabel,
            startLine,
            totalLines,
            safetyWarning,
            sendWarnings: sendProgressRef.current?.warnings,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
          });

    const token = {
      workflowId: expectedWorkflowId,
      signature: snap.currentSignature,
      dialogId: null,
      invalidated: false,
    };
    activeConfirmRef.current = token;
    const confirmPromise =
      snap.confirmStyle === "sheet"
        ? showConfirmFn(resumePrompt.message, resumePrompt)
        : showConfirmFn(resumePrompt.message, {
            title: resumePrompt.title,
            tone: "warning",
            danger: resumePrompt.danger,
            confirmText: resumePrompt.confirmText,
            cancelText: "取消",
            defaultFocus: "cancel",
          });
    const opened = getCurrentDialog();
    if (opened) token.dialogId = opened.id;

    let confirmed = false;
    try {
      confirmed = Boolean(await confirmPromise);
    } finally {
      if (activeConfirmRef.current === token) activeConfirmRef.current = null;
    }
    if (!confirmed || token.invalidated) {
      latestRef.current.onLog?.("DISPATCH", "已取消断点续雕确认，机器未启动", "info");
      return false;
    }
    if (abandonedByEstop(pressCount, "断点续雕")) return false;
    if (
      previewBusyRef?.current
      || previewStaleRef?.current
      || workflowRef?.current?.workflow_id !== expectedWorkflowId
    ) {
      latestRef.current.onLog?.("GATE", "确认期间参数已改动，已拦截旧刀路续雕", "warn");
      void showAlertFn("确认期间参数已修改，已拦截旧刀路断点续雕！", { title: "参数已变更 · 拦截续雕", tone: "warning" });
      return false;
    }

    if (sendInFlightRef.current) return false;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatusRef.current;
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef?.current;
      if (blockIfConnectedElsewhere("断点续雕失败 · 所选通道未连接")) {
        setOverlayStatus(prevOverlayStatus);
        return false;
      }
      if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", "确认期间连接目标已变更，已拦截续雕", "warn");
        void showAlertFn("确认期间目标设备已变更，请核对设备后再重试断点续雕。", {
          title: "目标设备已变更 · 拦截续雕",
          tone: "warning",
        });
        return false;
      }
      let isConnected = connectionStatusRef?.current?.connected;
      if (!isConnected && typeof latestRef.current.verifyConnectionBeforeSend === "function") {
        latestRef.current.onLog?.("GATE", "正在自动执行快速握手校验...", "info");
        isConnected = await latestRef.current.verifyConnectionBeforeSend();
        if (abandonedByEstop(pressCount, "断点续雕")) {
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (
          previewBusyRef?.current
          || previewStaleRef?.current
          || workflowRef?.current?.workflow_id !== expectedWorkflowId
        ) {
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间参数已改动，已拦截旧刀路续雕", "warn");
          void showAlertFn("自动握手期间参数已修改，已拦截旧刀路断点续雕！", {
            title: "参数已变更 · 拦截续雕",
            tone: "warning",
          });
          return false;
        }
        if (blockIfConnectedElsewhere("断点续雕失败 · 所选通道未连接")) {
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间连接目标已变更，已拦截续雕", "warn");
          void showAlertFn("握手校验期间目标设备已变更，请核对设备后再重试断点续雕。", {
            title: "目标设备已变更 · 拦截续雕",
            tone: "warning",
          });
          return false;
        }
      }
      if (!isConnected) {
        setOverlayStatus(prevOverlayStatus);
        void showAlertFn("未检测到控制器连接，请确认设备已开机并完成握手！", { title: "断点续雕失败", tone: "error" });
        return false;
      }
      if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef?.current);
        latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
        void showAlertFn(reason, { title: "断点续雕失败 · 激光机正在运行", tone: "warning" });
        return false;
      }

      latestRef.current.onLog?.("DISPATCH", `正在从第 ${startLine} 行发起断点续雕，剩余代码即将继续流式下发...`, "info");

      const liveDeviceConnection = deviceConnectionRef?.current;
      const payload = {
        action: "resume",
        workflow_id: expectedWorkflowId,
        confirmed: true,
        ...workbenchConnectionFields(liveDeviceConnection),
      };
      trackInFlightFn(expectedWorkflowId, estopTargetArgs(connectionFormRef?.current));

      const res = await postJsonFn("/api/workflow", payload);
      if (isApprovalRequiredResponse(res)) {
        settleInFlightFn(expectedWorkflowId);
        const msg = approvalPendingMessage(res, "断点续雕");
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("DISPATCH", msg, "warn");
        void showAlertFn(msg, { title: "等待桌面审批", tone: "info" });
        return false;
      }
      if (res?.ok && res.data?.success) {
        const sr = res.data.result?.send_result || {};
        const resolvedTarget = estopTargetFromDescription(sr.target);
        if (resolvedTarget) trackInFlightFn(expectedWorkflowId, resolvedTarget);
        const total = sr.total_lines || sendProgressRef.current?.total || 0;
        const sent = sr.lines_sent || sendProgressRef.current?.sent || 0;
        const nextProgress = sendProgressFromResult(sr) || { sent, total, target: sr.target || "" };
        setSendProgress(nextProgress);
        if (Array.isArray(nextProgress.warnings)) {
          for (const warn of nextProgress.warnings) {
            latestRef.current.onLog?.("GATE", warn, "warn");
          }
        }
        latestRef.current.onLog?.("STREAM", `断点续雕已启动：正在从第 ${startLine}/${total} 行继续执行`, "ok");
        setOverlayStatus("running");
        startStatusPolling(expectedWorkflowId, nextProgress);
        latestRef.current.onSendAccepted?.(res.data.result);
        return true;
      }
      if (res?.status === 0) {
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        setSendProgress((prev) => sendProgressForUnknownResult(prev, latestRef.current.gcodeLineCount, canonicalTarget));
        const warn = "断点续雕请求断连或超时，后端可能已恢复加工，正在持续查询原任务状态，请勿重复续雕；必要时请按急停。";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        latestRef.current.onLog?.("DISPATCH", warn, "warn");
        void showAlertFn(warn, { title: "续雕结果未知 · 禁止盲目重发", tone: "warning" });
        startStatusPolling(expectedWorkflowId);
        return false;
      }

      settleInFlightFn(expectedWorkflowId);
      setOverlayStatus("failed");
      const reason = res?.data?.result || "断点恢复失败";
      latestRef.current.onLog?.("DISPATCH", reason, "error");
      void showAlertFn(reason, { title: "断点恢复失败", tone: "error" });
      return false;
    } catch (e) {
      const deviceConnection = deviceConnectionRef?.current;
      const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
      setSendProgress((prev) => sendProgressForUnknownResult(prev, latestRef.current.gcodeLineCount, canonicalTarget));
      const warn = `恢复发送网络异常（${e.message}），后端可能已启动续雕，正在查询原任务状态，请勿重复续雕。`;
      setOverlayStatus("running");
      setPollSafetyNotice(warn);
      latestRef.current.onLog?.("DISPATCH", warn, "warn");
      startStatusPolling(expectedWorkflowId);
      return false;
    } finally {
      sendInFlightRef.current = false;
    }
  }, [
    abandonedByEstop,
    blockIfConnectedElsewhere,
    connectionFormRef,
    connectionStatusRef,
    deviceConnectionRef,
    postJsonFn,
    previewBusyRef,
    previewStaleRef,
    settleInFlightFn,
    showAlertFn,
    showConfirmFn,
    startStatusPolling,
    trackInFlightFn,
    workflowRef,
  ]);

  const resumeSend = useCallback(async () => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(resumeSendFlowRef, resumeSendFlow);
  }, [resumeSendFlow]);

  const cancelJob = useCallback(async () => {
    const wfId = workflowRef?.current?.workflow_id;
    if (!wfId) return false;
    const confirmed = await showConfirmFn(
      "将停止后续刀路发送并走安全停机序列，记录当前已完成行号以便之后断点续雕。\n（若遇紧急异常请直接点红色「0x18 急停」或按机器实体急停）",
      {
        title: "暂停并取消当前雕刻",
        tone: "warning",
        confirmText: "取消加工",
        cancelText: "继续雕刻",
      },
    );
    if (!confirmed) return false;
    try {
      const res = await postJsonFn("/api/workflow", {
        action: "cancel",
        workflow_id: wfId,
      });
      if (res?.ok && res.data?.success) {
        latestRef.current.onLog?.(
          "CANCEL",
          "已发出取消请求，等待控制器停稳并更新断点状态（请求发出不等于机器已物理停机）",
          "warn",
        );
        return true;
      }
      const reason = res?.data?.result || "取消请求未成功";
      latestRef.current.onLog?.("CANCEL", reason, "error");
      void showAlertFn(reason, { title: "取消未成功", tone: "error" });
      return false;
    } catch (e) {
      latestRef.current.onLog?.("CANCEL", `取消请求异常: ${e.message}`, "error");
      return false;
    }
  }, [postJsonFn, showAlertFn, showConfirmFn, workflowRef]);

  const canResume = canResumeJob(
    sendProgress,
    overlayStatus,
    dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined,
  );

  return {
    overlayStatus,
    setOverlayStatus,
    sendProgress,
    setSendProgress,
    pollSafetyNotice,
    setPollSafetyNotice,
    canResume,
    startSend,
    resumeSend,
    cancelJob,
    stopPolling,
    lastSentSha256,
    setLastSentSha256,
    resetRunState,
  };
}
