import { useEffect, useRef, useState } from "react";
import { framingOutline } from "../../shared/job/aiPreviewState.js";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { isApprovalRequiredResponse } from "../../shared/job/approvalState.js";
import { connectionTargetKey } from "../../shared/device/deviceConnection.js";
import {
  buildDrawFramingPayload,
  drawFramingOutlineError,
  drawTargetMissingText,
  drawTargetReady,
  formatFramingStatus,
  framingConfirmText,
} from "../../shared/engrave/drawConnection.js";
import { drawFramingExtent } from "../../shared/device/registrationState.js";
import { estopPressCount } from "../../shared/job/estopBus.js";
import { runExclusive } from "../../shared/engrave/workbenchParams.js";

/**
 * 创作画板走边框 Hook：
 * - 固定不出光（`power: 0`），先确认再下发；
 * - 确认前后各核对一次预览未过期、workflowId 未变、通道一致、目标设备未漂移、外轮廓未越界。
 */
export function useDrawFraming({
  form,
  formRef,
  busy,
  setBusy,
  workflowId,
  workflowIdRef,
  result,
  previewStale,
  previewStaleRef,
  hostReady,
  framingShape,
  blockIfDrawDeviceUnavailable,
  setStatus,
  postJsonFn = postJson,
  showAlertFn = showAlert,
  showConfirmFn = showConfirm,
}) {
  const [framingBusy, setFramingBusy] = useState(false);
  const [framingNote, setFramingNote] = useState("");
  const framingFlowRef = useRef(false);

  useEffect(() => {
    setFramingNote("");
  }, [workflowId]);

  async function runFraming() {
    if (busy || framingBusy) return undefined;
    return runExclusive(framingFlowRef, async () => {
      if (busy || framingBusy) return;
      if (previewStale) {
        setStatus("画布或参数已改动，请先重新生成预览后再走边框");
        return;
      }
      if (!hostReady) {
        setStatus(drawTargetMissingText(form));
        return;
      }
      if (blockIfDrawDeviceUnavailable("走边框失败 · 所选通道未连接")) return;
      const expectedTargetKey = connectionTargetKey(formRef.current);
      const extent = drawFramingExtent(result?.result, form.origin);
      if (!extent) {
        setStatus("当前任务没有可走的边框范围");
        return;
      }
      const { width, height, frame } = extent;
      const registered = Boolean(result?.result?.registration);
      // 走边框会实际移动机器，单击不得直接执行；一律不出光
      const outline = framingShape === "hull" ? framingOutline(result?.result?.artifacts) : null;
      const outlineErr = outline ? drawFramingOutlineError(width, height, outline, frame) : null;
      if (outlineErr) {
        setStatus(outlineErr);
        return;
      }
      const payload = buildDrawFramingPayload(form, width, height, outline, frame);
      const effectiveWidth = payload.max_x - payload.min_x;
      const effectiveHeight = payload.max_y - payload.min_y;
      const press = estopPressCount();
      const confirmed = await showConfirmFn(
        framingConfirmText(form, effectiveWidth, effectiveHeight, outline?.length || 0, registered),
        {
          title: "确认走边框（机器将移动）",
          tone: "warning",
          confirmText: "开始走边框",
          cancelText: "取消",
        },
      );
      if (!confirmed || press !== estopPressCount()) {
        setStatus("已取消走边框，机器未移动");
        return;
      }
      if (previewStaleRef.current || workflowIdRef.current !== workflowId) {
        setStatus("确认期间画布或参数已变更，已拦截走边框，请先重新生成预览");
        return;
      }
      if (blockIfDrawDeviceUnavailable("走边框失败 · 所选通道未连接")) return;
      if (connectionTargetKey(formRef.current) !== expectedTargetKey || !drawTargetReady(formRef.current)) {
        const msg = "确认期间目标设备已变更，已拦截走边框，请核对设备后再试";
        setStatus(msg);
        void showAlertFn(msg, { title: "目标设备已变更 · 拦截走边框", tone: "warning" });
        return;
      }
      setBusy(true);
      setFramingBusy(true);
      setFramingNote("正在沿作品外框移动激光头对位（激光关闭）…");
      setStatus("正在走边框（激光关闭，只移动激光头）…顶栏急停可随时停止");
      try {
        const res = await postJsonFn("/api/device/framing", payload);
        setStatus(formatFramingStatus(res, effectiveWidth, effectiveHeight), { sticky: !(res?.ok && res?.data?.success) });
        if (isApprovalRequiredResponse(res)) {
          setFramingNote("边框对位请求已提交，正在等待桌面端批准");
        } else if (res?.ok && res?.data?.success) {
          setFramingNote(
            res?.data?.result?.dry_run
              ? "走边框已完成（空跑模式已拦截出光），看位置对不对，对了就点“开始雕刻”"
              : "边框对位移动已完成，看位置对不对，对了就点“开始雕刻”",
          );
        } else {
          setFramingNote("边框对位未完成，请核对上方提示与设备连接");
        }
      } catch (e) {
        setStatus(`走边框请求失败：${e.message || e}`, { sticky: true });
        setFramingNote("边框对位请求失败，请检查设备连接");
      } finally {
        setFramingBusy(false);
        setBusy(false);
      }
    });
  }

  return {
    framingBusy,
    framingNote,
    setFramingNote,
    runFraming,
  };
}
