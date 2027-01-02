import { useCallback, useEffect, useRef, useState } from "react";
import { framingRequest, framingShapeText } from "../shared/job/aiPreviewState.js";
import { postJson } from "../api/client.js";
import { getCurrentDialog, resolveDialog, showAlert, showConfirm } from "../ui/appDialog.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../shared/job/approvalState.js";
import { connectedChannelMismatchReason } from "../shared/job/confirmSend.js";
import { connectionTargetKey } from "../shared/device/deviceConnection.js";
import { drawConnectionPayload, drawTargetLabel, drawTargetReady } from "../shared/engrave/drawConnection.js";
import { estopPressCount } from "../shared/job/estopBus.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { runExclusive } from "../shared/engrave/workbenchParams.js";
import { buildMakeFramingDialogOptions } from "./makeConfirmPrompt.js";

/**
 * 走边框 Hook（会真实驱动激光头移动）：
 * - 固定不出光（`power: 0`、`relative_to_head: true`），无 `frame_mm` 的刀路不给走；
 * - 确认前与确认后各复查一次：预览未过期且未在更新、workflow_id 未变、通道一致、目标未漂移、无外部占用、未按急停；
 * - 确认框开着时若预览或输入发生变化，立即自动作废并关闭确认框。
 */
export function useEngraveFraming({
  workflowRef,
  previewStaleRef,
  previewBusyRef = null,
  currentWorkflowId = "",
  currentSignature = "",
  previewStale = false,
  dimensions = null,
  connectionFormRef,
  connectionStatusRef,
  framingShape = "box",
  busy = false,
  confirmStyle = "legacy",
  onLog = null,
  postJsonFn = postJson,
  showConfirmFn = showConfirm,
  showAlertFn = showAlert,
} = {}) {
  const [framingBusy, setFramingBusy] = useState(false);
  const framingBusyRef = useRef(false);
  const framingFlowRef = useRef(false);
  const activeConfirmRef = useRef(null);

  const busyRef = useRef(busy);
  const framingShapeRef = useRef(framingShape);
  const dimensionsRef = useRef(dimensions);
  const onLogRef = useRef(onLog);

  busyRef.current = busy;
  framingShapeRef.current = framingShape;
  dimensionsRef.current = dimensions;
  onLogRef.current = onLog;

  // 确认框开着时预览或输入变了，立刻作废并关掉该确认框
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

  const blockIfConnectedElsewhere = useCallback(
    (title, action = "走边框") => {
      const msg = connectedChannelMismatchReason(connectionStatusRef?.current, connectionFormRef?.current);
      if (!msg) return false;
      onLogRef.current?.("GATE", `${action}被安全门禁拦截：${msg}`, "warn");
      void showAlertFn(msg, { title, tone: "warning" });
      return true;
    },
    [connectionFormRef, connectionStatusRef, showAlertFn],
  );

  const framingFlow = useCallback(async () => {
    const currentWorkflow = workflowRef?.current;
    const isPreviewBusy = Boolean(busyRef.current || previewBusyRef?.current);
    if (isPreviewBusy || framingBusyRef.current || !currentWorkflow?.workflow_id) return;
    if (previewStaleRef?.current) {
      void showAlertFn("左侧参数已改动，请先重新生成轨迹再走边框。", { title: "预览已过期", tone: "warning" });
      return;
    }
    const liveForm = connectionFormRef?.current;
    if (!drawTargetReady(liveForm)) {
      void showAlertFn(
        liveForm?.connection_mode === "serial"
          ? "请先点击顶栏硬件状态或「修改连接」选择有效串口"
          : "请先点击顶栏硬件状态或「修改连接」填写控制器 IP 地址",
        { title: "尚未指定雕刻机", tone: "warning" },
      );
      return;
    }
    if (blockIfConnectedElsewhere("走边框失败 · 所选通道未连接", "走边框")) return;
    if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef?.current);
      onLogRef.current?.("FRAMING", reason, "warn");
      void showAlertFn(reason, { title: "激光机正在运行", tone: "warning" });
      return;
    }

    const pressCount = estopPressCount();
    const expectedWorkflowId = currentWorkflow.workflow_id;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const req = framingRequest(currentWorkflow, drawConnectionPayload(liveForm), {
      shape: framingShapeRef.current,
    });
    if (!req) {
      void showAlertFn("当前刀路没有相对起点的边框范围（外部导入刀路起点由文件自身决定），无法直接走边框。", {
        title: "不支持走边框",
        tone: "info",
      });
      return;
    }
    // 走边框固定不出光
    req.power = 0;

    const w = Math.round((req.max_x - req.min_x) * 10) / 10;
    const h = Math.round((req.max_y - req.min_y) * 10) / 10;
    const targetName = drawTargetLabel(liveForm);

    const token = {
      workflowId: expectedWorkflowId,
      signature: currentSignature,
      dialogId: null,
      invalidated: false,
    };
    activeConfirmRef.current = token;
    const confirmPromise =
      confirmStyle === "sheet"
        ? (() => {
            const opts = buildMakeFramingDialogOptions({
              req,
              workflow: currentWorkflow,
              targetLabel: targetName,
              dimensions: dimensionsRef.current,
            });
            return showConfirmFn(opts.message, opts);
          })()
        : showConfirmFn(
            `目标设备：${targetName}\n激光头将从当前位置出发，${framingShapeText(req)}绕一圈再回到原处（默认不出光）。\n请确认机器周围无障碍物；运行期间顶栏急停可随时停止。`,
            {
              title: "确认先走边框（机器将移动）",
              tone: "warning",
              confirmText: "开始走边框",
              cancelText: "取消",
              defaultFocus: "cancel",
            },
          );
    const opened = getCurrentDialog();
    if (opened) token.dialogId = opened.id;

    let confirmed = false;
    try {
      confirmed = Boolean(await confirmPromise);
    } finally {
      if (activeConfirmRef.current === token) activeConfirmRef.current = null;
    }
    if (!confirmed && !token.invalidated) return;

    if (estopPressCount() !== pressCount) {
      onLogRef.current?.("GATE", "已按急停，走边框已放弃", "warn");
      return;
    }
    if (token.invalidated) {
      onLogRef.current?.("FRAMING", "确认期间预览已变动，本次走边框确认已作废", "info");
      void showAlertFn("内容或参数刚更新，激光头没有移动。请看一眼新预览，再点一次走边框。", {
        title: "这次没有走边框",
        tone: "warning",
      });
      return;
    }
    if (
      Boolean(busyRef.current || previewBusyRef?.current)
      || previewStaleRef?.current
      || workflowRef?.current?.workflow_id !== expectedWorkflowId
    ) {
      onLogRef.current?.("FRAMING", "确认期间参数或预览已变更，已拦截走边框", "warn");
      void showAlertFn("确认期间参数或预览已变化，请等待新预览就绪后再走边框。", {
        title: "预览已变更 · 拦截走边框",
        tone: "warning",
      });
      return;
    }
    if (blockIfConnectedElsewhere("走边框失败 · 所选通道未连接", "走边框")) return;
    if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
      onLogRef.current?.("FRAMING", "确认期间连接目标已变更，已拦截走边框", "warn");
      void showAlertFn("确认期间目标设备已变更，请核对设备后再重新走边框。", {
        title: "目标设备已变更 · 拦截走边框",
        tone: "warning",
      });
      return;
    }
    if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef?.current);
      onLogRef.current?.("FRAMING", reason, "warn");
      void showAlertFn(reason, { title: "激光机正在运行", tone: "warning" });
      return;
    }

    framingBusyRef.current = true;
    setFramingBusy(true);
    onLogRef.current?.("FRAMING", `正在向 ${targetName} 请求走边框（${w} × ${h} mm，不出光）...`, "info");
    try {
      const res = await postJsonFn("/api/device/framing", req);
      if (isApprovalRequiredResponse(res)) {
        const msg = approvalPendingMessage(res, "走边框");
        onLogRef.current?.("FRAMING", msg, "warn");
        void showAlertFn(msg, { title: "等待桌面审批", tone: "info" });
      } else if (res?.ok && res.data?.success) {
        const dryNote = res.data?.result?.dry_run ? "空跑模式已拦截出光" : "未出光";
        onLogRef.current?.(
          "FRAMING",
          `走边框完成（${w} × ${h} mm，${dryNote}），确认木牌位置无误后可点击【开始雕刻】`,
          "ok",
        );
      } else {
        const reason = (typeof res?.data?.result === "string" && res.data.result) || "走边框未完成";
        onLogRef.current?.("FRAMING", `走边框未完成：${reason}`, "error");
        void showAlertFn(reason, { title: "走边框未完成", tone: "error" });
      }
    } catch (e) {
      onLogRef.current?.("FRAMING", `走边框网络异常：${e.message}`, "error");
      void showAlertFn(`走边框请求异常：${e.message}`, { title: "走边框失败", tone: "error" });
    } finally {
      framingBusyRef.current = false;
      setFramingBusy(false);
    }
  }, [
    blockIfConnectedElsewhere,
    confirmStyle,
    connectionFormRef,
    connectionStatusRef,
    currentSignature,
    postJsonFn,
    previewBusyRef,
    previewStaleRef,
    showAlertFn,
    showConfirmFn,
    workflowRef,
  ]);

  const runFraming = useCallback(async () => {
    if (busyRef.current || previewBusyRef?.current || framingBusyRef.current) return undefined;
    return runExclusive(framingFlowRef, framingFlow);
  }, [framingFlow, previewBusyRef]);

  return {
    runFraming,
    framingBusy,
    framingBusyRef,
  };
}
