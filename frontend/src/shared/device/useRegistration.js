import { useEffect, useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { estopTargetArgs } from "../job/globalEstop.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../job/approvalState.js";
import { drawConnectionPayload, drawTargetLabel, drawTargetReady } from "../engrave/drawConnection.js";
import { connectedTargetMismatch, connectionTargetKey, describeConnectedTargetKey } from "./deviceConnection.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { runExclusive } from "../engrave/workbenchParams.js";
import {
  POINTER_MAX_POWER,
  REGISTRATION_SESSION_KEY,
  START_DRIFT_TOLERANCE_MM,
  designPoint,
  distance,
  jobBounds,
  jogRequest,
  pointerFireConfirm,
  pointerFireRequest,
  readRegistrationSession,
  recordedPoint,
  registrationPreviewPayload,
  registrationSummary,
  writeRegistrationSession,
} from "./registrationState.js";

const DEFAULT_ANCHORS = ["lower_left", "lower_right"];

/**
 * 两点对位的状态与动作（界面见 `components/RegistrationPanel.jsx` 与画板 `features/draw/DrawRegistration.jsx`）：
 * 记录点、点动解锁、低功率点射与生成对位预览；每个会动机器或出光的动作都先确认，确认后按最新设备状态再核对一遍。
 */
export function useRegistration({
  workflow,
  connectionForm,
  connectionStatus = null,
  disabled,
  machineMotion,
  workArea = null,
  onLog,
  onRegistered,
  sessionKey = REGISTRATION_SESSION_KEY,
}) {
  const isRegistered = Boolean(workflow?.registration);
  const [saved] = useState(() => readRegistrationSession(globalThis.sessionStorage, sessionKey));
  const [source, setSource] = useState(() => saved?.source || null);
  const [anchors, setAnchors] = useState(() => saved?.anchors || DEFAULT_ANCHORS);
  const [custom, setCustom] = useState(() => saved?.custom || [{ x: "", y: "" }, { x: "", y: "" }]);
  const [points, setPoints] = useState(() => saved?.points || [null, null]);
  const [allowScale, setAllowScale] = useState(() => Boolean(saved?.allowScale));
  // 点动解锁时确认过的目标键：目标一变就重新上锁，方向键不能不经确认去驱动另一台机器
  const [jogArmedKey, setJogArmedKey] = useState("");
  const [step, setStep] = useState(1);
  const [working, setWorking] = useState("");
  // 低功率点射：默认关闭、不记忆；本页第一次点射弹完整安全提醒
  const [pointerEnabled, setPointerEnabled] = useState(false);
  const [pointerPower, setPointerPower] = useState(POINTER_MAX_POWER);
  const [pointerDuration, setPointerDuration] = useState(100);
  const [pointerWarned, setPointerWarned] = useState(false);

  // 当前任务不是对位结果时，它就是对位的原任务；换了原任务就清掉旧的记录点
  const workflowId = workflow?.workflow_id;
  const workflowArtifacts = workflow?.artifacts;
  const sourceId = source?.workflow_id;
  useEffect(() => {
    if (!workflowId || isRegistered || sourceId === workflowId) return;
    setSource({ workflow_id: workflowId, bounds: jobBounds(workflowArtifacts) });
    setPoints([null, null]);
  }, [workflowId, isRegistered, workflowArtifacts, sourceId]);

  useEffect(() => {
    writeRegistrationSession(source ? { source, anchors, custom, points, allowScale } : null, globalThis.sessionStorage, sessionKey);
  }, [source, anchors, custom, points, allowScale, sessionKey]);

  const bounds = source?.bounds || null;
  const design = anchors.map((anchor, index) => designPoint(bounds, anchor, custom[index]));
  const target = drawTargetReady(connectionForm) ? drawConnectionPayload(connectionForm) : null;
  const stopTarget = estopTargetArgs(connectionForm);
  const currentTargetKey = connectionTargetKey(connectionForm);
  const jogArmed = Boolean(jogArmedKey) && jogArmedKey === currentTargetKey;
  const setJogArmed = (armed) => setJogArmedKey(armed ? connectionTargetKey(connectionFormRef.current) : "");
  // 已连接的是另一通道（只点了另一张通道卡）：所选通道没握手过，点动、读坐标与点射都不能发过去（2026-12-11）
  const elsewhereKey = connectedTargetMismatch(connectionStatus, connectionForm);
  const elsewhere = elsewhereKey ? describeConnectedTargetKey(elsewhereKey) : null;
  const externalBusy = isExternalMachineBusy(connectionStatus, false);
  const blocked = disabled || Boolean(working) || Boolean(elsewhereKey);
  const log = (text, level = "info") => onLog?.("REGISTER", text, level);
  const connectionFormRef = useRef(connectionForm);
  connectionFormRef.current = connectionForm;
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const disabledRef = useRef(disabled);
  disabledRef.current = disabled;
  const workingRef = useRef(working);
  workingRef.current = working;
  const armJogFlowRef = useRef(false);
  useEffect(() => {
    if (jogArmedKey && jogArmedKey !== currentTargetKey) setJogArmedKey("");
  }, [jogArmedKey, currentTargetKey]);
  const firePointerFlowRef = useRef(false);

  const requireTarget = () => {
    if (target) return true;
    showAlert("请先点击顶栏硬件状态或「修改连接」填写控制器 IP 或选择串口", { title: "尚未指定雕刻机", tone: "warning" });
    return false;
  };

  const armJog = async () => runExclusive(armJogFlowRef, async () => {
    if (blocked || externalBusy || !requireTarget()) return;
    const expectedTargetKey = connectionTargetKey(connectionFormRef.current);
    const ok = await showConfirm(
      `目标设备：${drawTargetLabel(connectionForm)}\n开启后，每点一次方向按钮激光头就按所选步长立即移动（激光关闭）。\n请确认机器周围无障碍物；顶栏急停随时可用。`,
      { title: "开启点动（机器将移动）", tone: "warning", confirmText: "开启点动", cancelText: "取消" },
    );
    if (!ok) return;
    const latestForm = connectionFormRef.current;
    const latestStatus = connectionStatusRef.current;
    if (
      disabledRef.current
      || workingRef.current
      || connectionTargetKey(latestForm) !== expectedTargetKey
      || Boolean(connectedTargetMismatch(latestStatus, latestForm))
      || isExternalMachineBusy(latestStatus, false)
    ) {
      return;
    }
    setJogArmed(true);
  });

  const jog = async (dx, dy) => {
    if (!jogArmed || blocked || externalBusy || !stopTarget) return;
    const req = jogRequest(stopTarget, dx * step, dy * step);
    if (!req) return;
    setWorking("jog");
    try {
      const res = await postJson("/api/safe-action", req);
      if (isApprovalRequiredResponse(res)) {
        const msg = approvalPendingMessage(res, "点动");
        log(msg, "warn");
        showAlert(msg, { title: "等待桌面审批", tone: "info" });
      } else if (!(res.ok && res.data?.success)) {
        const reason = (typeof res.data?.result === "string" && res.data.result) || "点动没有完成";
        log(`点动没有完成：${reason}`, "error");
        showAlert(reason, { title: "点动没有完成", tone: "error" });
        setJogArmed(false);
      }
    } catch (e) {
      log(`点动请求异常：${e.message}`, "error");
      setJogArmed(false);
    } finally {
      setWorking("");
    }
  };

  // 低功率点射：每次都先确认（第一次带护目镜等安全提醒），runExclusive 防连点重入，确认后按最新 ref 复查通道与忙碌态
  const firePointer = async () => runExclusive(firePointerFlowRef, async () => {
    if (!pointerEnabled || blocked || !requireTarget()) return;
    if (isExternalMachineBusy(connectionStatusRef.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef.current);
      log(`点射被安全门禁拦截：${reason}`, "warn");
      showAlert(reason, { title: "没有点射 · 激光机正在运行", tone: "warning" });
      return;
    }
    const req = pointerFireRequest(target, pointerPower, pointerDuration);
    if (!req) {
      showAlert("点射功率或时长超出允许范围", { title: "没有点射", tone: "warning" });
      return;
    }
    const expectedTargetKey = connectionTargetKey(connectionFormRef.current);
    const dialog = pointerFireConfirm({
      targetLabel: drawTargetLabel(connectionForm),
      power: req.power,
      durationMs: req.duration_ms,
      first: !pointerWarned,
    });
    const confirmed = await showConfirm(dialog.message, {
      title: dialog.title,
      tone: "warning",
      danger: true,
      confirmText: dialog.confirmText,
      cancelText: "取消",
    });
    if (!confirmed) return;
    setPointerWarned(true);
    if (disabledRef.current || workingRef.current) return;
    const latestForm = connectionFormRef.current;
    const latestStatus = connectionStatusRef.current;
    const latestElsewhere = connectedTargetMismatch(latestStatus, latestForm);
    if (latestElsewhere) {
      const info = describeConnectedTargetKey(latestElsewhere);
      const selected = drawTargetReady(latestForm) ? drawTargetLabel(latestForm) : "未填写完整的通道";
      const msg = `当前连着的是${info.modeLabel} ${info.targetText}，但所选通道是 ${selected}。请在连接面板切回已连接的通道，或先连接所选通道后再试。`;
      log(`点射被安全门禁拦截：${msg}`, "warn");
      showAlert(msg, { title: "没有点射 · 所选通道未连接", tone: "warning" });
      return;
    }
    if (connectionTargetKey(latestForm) !== expectedTargetKey || !drawTargetReady(latestForm)) {
      const msg = "确认期间目标设备已变更，已取消本次点射，请核对设备后再试。";
      log(`点射被安全门禁拦截：${msg}`, "warn");
      showAlert(msg, { title: "目标设备已变更 · 没有点射", tone: "warning" });
      return;
    }
    if (isExternalMachineBusy(latestStatus, false)) {
      const reason = externalMachineBusyReason(latestStatus);
      log(`点射被安全门禁拦截：${reason}`, "warn");
      showAlert(reason, { title: "没有点射 · 激光机正在运行", tone: "warning" });
      return;
    }
    setWorking("fire");
    try {
      const res = await postJson("/api/device/pointer-fire", req);
      if (res.ok && res.data?.success) {
        if (res.data?.result?.dry_run || res.data?.result?.laser_on === false) {
          const msg = "空跑模式已拦截出光（强制 S0），未产生激光光斑";
          log(`点射完成：${msg}`, "warn");
          showAlert(msg, { title: "空跑模式已拦截出光", tone: "warning" });
        } else {
          log(`点射完成（S${req.power}，${req.duration_ms} ms），激光已关闭`, "ok");
        }
      } else {
        const reason = (typeof res.data?.result === "string" && res.data.result) || "点射没有完成";
        log(`点射没有完成：${reason}`, "error");
        showAlert(`${reason}\n如果激光可能仍亮着，请立即按顶栏急停或机器实体急停。`, { title: "点射没有完成", tone: "error" });
      }
    } catch (e) {
      log(`点射请求异常：${e.message}`, "error");
      showAlert(`点射请求异常：${e.message}\n请到设备旁确认激光已关闭，必要时按急停。`, { title: "点射状态未知", tone: "error" });
    } finally {
      setWorking("");
    }
  });

  const readPosition = async () => {
    const res = await postJson("/api/registration/read-position", target);
    if (res.ok && res.data?.success) {
      const point = recordedPoint(res.data.result);
      if (point) return { point };
    }
    return { error: (typeof res.data?.result === "string" && res.data.result) || "读不到激光头位置" };
  };

  const record = async (index) => {
    if (blocked || !requireTarget()) return;
    if (index === 1 && !points[0]) {
      showAlert("请先记录第 1 个标记点", { title: "顺序不对", tone: "warning" });
      return;
    }
    setWorking(`record-${index}`);
    try {
      const { point, error } = await readPosition();
      if (error) {
        log(`记录第 ${index + 1} 点失败：${error}`, "error");
        showAlert(error, { title: "没记录上", tone: "error" });
        return;
      }
      const next = [...points];
      next[index] = point;
      if (index === 0) next[1] = null;
      setPoints(next);
      log(`已记录第 ${index + 1} 个标记点（${point.frame.toUpperCase()} ${point.x.toFixed(3)}, ${point.y.toFixed(3)}）`, "ok");
    } finally {
      setWorking("");
    }
  };

  const createPreview = async () => {
    if (blocked || !requireTarget()) return;
    const payload = registrationPreviewPayload({
      workflowId: source?.workflow_id,
      design,
      measured: points,
      allowScale,
      machineMotion,
      target,
      workArea,
    });
    if (payload.error) {
      showAlert(payload.error, { title: "还不能生成对位预览", tone: "warning" });
      return;
    }
    setWorking("preview");
    try {
      // 新任务以第 2 个标记点为起点：先核对激光头还停在那里
      const { point, error } = await readPosition();
      if (error) {
        showAlert(`核对激光头位置失败：${error}`, { title: "没生成", tone: "error" });
        return;
      }
      if (point.frame !== points[1].frame || distance(point, points[1]) > START_DRIFT_TOLERANCE_MM) {
        showAlert(
          `激光头已离开第 2 个标记点（相差 ${distance(point, points[1]).toFixed(2)} mm）。请点动回到第 2 个标记点上，或重新记录第 2 点。`,
          { title: "激光头不在第 2 个标记点", tone: "warning" },
        );
        return;
      }
      const res = await postJson("/api/registration/preview", payload);
      if (res.ok && res.data?.success) {
        const record = res.data.result;
        for (const line of registrationSummary(record.registration)) log(line, "info");
        log(`对位预览已生成：${record.workflow_id}，尚未发送；开刻前激光头保持在第 2 个标记点`, "ok");
        await onRegistered?.(record);
      } else {
        const reason = (typeof res.data?.result === "string" && res.data.result) || "对位预览生成失败";
        log(`对位预览没有生成：${reason}`, "error");
        showAlert(reason, { title: "对位预览没有生成", tone: "error" });
      }
    } catch (e) {
      log(`对位预览请求异常：${e.message}`, "error");
    } finally {
      setWorking("");
    }
  };

  const reset = () => {
    setPoints([null, null]);
    setJogArmed(false);
    setPointerEnabled(false);
  };

  return {
    isRegistered,
    source,
    bounds,
    design,
    anchors,
    setAnchors,
    custom,
    setCustom,
    points,
    allowScale,
    setAllowScale,
    jogArmed,
    setJogArmed,
    step,
    setStep,
    working,
    pointerEnabled,
    setPointerEnabled,
    pointerPower,
    setPointerPower,
    pointerDuration,
    setPointerDuration,
    elsewhere,
    blocked,
    armJog,
    jog,
    firePointer,
    record,
    createPreview,
    reset,
  };
}
