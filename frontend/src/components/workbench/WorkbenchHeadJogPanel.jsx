import React, { useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { readFoldOpen, writeFoldOpen } from "../../shared/lib/foldState.js";
import {
  HEAD_JOG_FOLD_ID,
  WORKBENCH_JOG_STEPS_MM,
  createHeadSafeActionRunner,
  resolveHeadJogGuard,
} from "../../shared/device/registrationState.js";

const JOG_DIRECTIONS = [
  { key: "y-plus", area: "up", label: "↑ Y+", dx: 0, dy: 1, dirText: "Y+" },
  { key: "x-minus", area: "left", label: "← X−", dx: -1, dy: 0, dirText: "X−" },
  { key: "x-plus", area: "right", label: "X+ →", dx: 1, dy: 0, dirText: "X+" },
  { key: "y-minus", area: "down", label: "↓ Y−", dx: 0, dy: -1, dirText: "Y−" },
];

/**
 * 现场移头与对刀原点折叠面板（2026-11-23 r60 B3，工作台与创作画板共用）：
 * - 默认收起，展开状态按 `foldState` 记忆；
 * - 只提供单步 0.1 / 0.5 / 1 / 5 / 10 mm 的十字 X±/Y± 点动、「设为工作原点」「回工作原点」「机械回零 $H」与「解锁 $X」；
 * - 全部动作先弹 `showConfirm` 二次确认，再走 `/api/safe-action` 与严格模式 R3 审批门禁；
 * - 未连接 / 未探测成功 / 正在加工或在途执行时禁用全部按钮并显示原因，同步锁拦截快速连点。
 */
export function WorkbenchHeadJogPanel({
  connectionForm,
  connectionStatus,
  busy = false,
  framingBusy = false,
  overlayStatus = "pending",
  activeJobs = [],
  onLog,
  idPrefix = "wb",
  foldId = HEAD_JOG_FOLD_ID,
}) {
  const [open, setOpen] = useState(() => readFoldOpen(foldId, false));
  const [step, setStep] = useState(1);
  const [workingAction, setWorkingAction] = useState("");

  const logRef = useRef(onLog);
  logRef.current = onLog;

  const preWorkGuard = resolveHeadJogGuard({
    connectionForm,
    connectionStatus,
    busy,
    framingBusy,
    overlayStatus,
    activeJobs,
    workingAction: "",
  });
  const latestGuardRef = useRef(preWorkGuard);
  latestGuardRef.current = preWorkGuard;

  const runnerRef = useRef(null);
  if (!runnerRef.current) {
    runnerRef.current = createHeadSafeActionRunner({
      confirmFn: showConfirm,
      postFn: postJson,
      alertFn: showAlert,
      onLog: (text, level) => logRef.current?.("SAFE", text, level),
      onWorkingChange: setWorkingAction,
      getLatestGuard: () => latestGuardRef.current,
    });
  }

  const guard = resolveHeadJogGuard({
    connectionForm,
    connectionStatus,
    busy,
    framingBusy,
    overlayStatus,
    activeJobs,
    workingAction,
  });

  const handleToggle = (e) => {
    e.preventDefault();
    const next = !open;
    setOpen(next);
    writeFoldOpen(foldId, next);
  };

  const id = (suffix) => `${idPrefix}-${suffix}`;

  return (
    <details className="fill-options wb-jog-panel" id={id("head-jog")} open={open}>
      <summary id={id("head-jog-toggle")} onClick={handleToggle}>
        <span className="fill-options-title">现场移头与对刀原点</span>
        <span className="fill-options-summary">
          {guard.disabled ? guard.shortSummary : `步长 ${step} mm · 激光关闭 · 每次操作先确认`}
        </span>
      </summary>
      <div className="wb-jog-body">
        <div className="wb-jog-controls" role="group" aria-label="现场移头与对刀原点控制">
          <div className="wb-jog-dirs wb-jog-pad" role="group" aria-label="十字点动方向">
            {JOG_DIRECTIONS.map((item) => (
              <button
                key={item.key}
                type="button"
                id={id(`jog-${item.key}`)}
                className={`btn btn-ghost wb-sec-btn wb-jog-btn wb-jog-pad--${item.area}`}
                disabled={guard.disabled}
                onClick={() => void runnerRef.current({ kind: "jog", dxUnit: item.dx, dyUnit: item.dy, stepMm: step }, guard)}
                title={guard.disabled ? guard.reason : `${item.dirText} 方向移动 ${step} mm（需二次确认，激光关闭）`}
              >
                {item.label}
              </button>
            ))}
            <button
              type="button"
              id={id("jog-return-origin")}
              className="btn btn-ghost wb-sec-btn wb-jog-btn wb-jog-pad--center"
              disabled={guard.disabled}
              onClick={() => void runnerRef.current({ kind: "return_origin" }, guard)}
              title={guard.disabled ? guard.reason : "激光关闭以 1000 mm/min 移回当前工作原点 G1 X0 Y0（需二次确认）"}
            >
              回原点
            </button>
          </div>
          <div className="wb-jog-side-col">
            <label className="wb-jog-step-label" htmlFor={id("jog-step")}>
              <span>单步距离</span>
              <select
                id={id("jog-step")}
                className="select-input wb-compact-select"
                value={step}
                disabled={guard.disabled}
                onChange={(e) => {
                  const next = Number(e.target.value);
                  if (WORKBENCH_JOG_STEPS_MM.includes(next)) {
                    setStep(next);
                  }
                }}
              >
                {WORKBENCH_JOG_STEPS_MM.map((mm) => (
                  <option key={mm} value={mm}>
                    {mm} mm
                  </option>
                ))}
              </select>
            </label>
            <div className="wb-jog-origin-actions">
              <button
                type="button"
                id={id("jog-set-origin")}
                className="btn btn-ghost wb-sec-btn wb-jog-btn"
                disabled={guard.disabled}
                onClick={() => void runnerRef.current({ kind: "set_origin" }, guard)}
                title={guard.disabled ? guard.reason : "把当前激光头位置设为工作原点 G92 X0 Y0（需二次确认）"}
              >
                设为工作原点
              </button>
              <button
                type="button"
                id={id("jog-home")}
                className="btn btn-ghost wb-sec-btn wb-jog-btn"
                disabled={guard.disabled || guard.homingDisabled}
                onClick={() => void runnerRef.current({ kind: "home" }, guard)}
                title={
                  guard.disabled
                    ? guard.reason
                    : guard.homingDisabled
                    ? guard.homingReason
                    : "发送 $H 执行机械回零（需限位开关与二次确认）"
                }
              >
                机械回零 $H
              </button>
              <button
                type="button"
                id={id("jog-unlock")}
                className="btn btn-ghost wb-sec-btn wb-jog-btn"
                disabled={guard.disabled}
                onClick={() => void runnerRef.current({ kind: "unlock" }, guard)}
                title={guard.disabled ? guard.reason : "发送 $X 解除控制器报警锁定（需二次确认）"}
              >
                解除报警 $X
              </button>
            </div>
          </div>
        </div>
        {guard.disabled ? (
          <p className="ob-sub wb-jog-note is-disabled-reason" id={id("jog-reason")} role="status">
            {guard.reason}
          </p>
        ) : null}
      </div>
    </details>
  );
}
