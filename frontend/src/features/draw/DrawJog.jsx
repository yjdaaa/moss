import React, { useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { WORKBENCH_JOG_STEPS_MM, createHeadSafeActionRunner, resolveHeadJogGuard } from "../../shared/device/registrationState.js";
import { Button, CardBlock, Disclosure, Segmented } from "../../ui/index.js";

const MOVES = [
  { key: "y-plus", area: "up", arrow: "↑", axis: "Y+", dx: 0, dy: 1 },
  { key: "x-minus", area: "left", arrow: "←", axis: "X−", dx: -1, dy: 0 },
  { key: "x-plus", area: "right", arrow: "→", axis: "X+", dx: 1, dy: 0 },
  { key: "y-minus", area: "down", arrow: "↓", axis: "Y−", dx: 0, dy: -1 },
];
const ACTIONS = [
  ["set_origin", "set-origin", "设为起点"],
  ["return_origin", "return-origin", "回起点"],
  ["home", "home", "机械回零"],
  ["unlock", "unlock", "解除报警"],
];

/** 移动激光头：每个动作都先弹确认，确认后按最新设备状态再核对一遍才发送；不能动时写明原因。 */
export function DrawJog({ connectionForm, connectionStatus, busy, framingBusy, jobActive, activeJobs, onLog, open, onOpenChange }) {
  const [step, setStep] = useState(1);
  const [workingAction, setWorkingAction] = useState("");
  const state = { connectionForm, connectionStatus, busy, framingBusy, overlayStatus: jobActive ? "running" : "pending", activeJobs };
  const latestGuard = useRef(null);
  latestGuard.current = resolveHeadJogGuard(state);
  const guard = resolveHeadJogGuard({ ...state, workingAction });
  const log = useRef(onLog);
  log.current = onLog;
  const [run] = useState(() => createHeadSafeActionRunner({
    confirmFn: showConfirm,
    postFn: postJson,
    alertFn: showAlert,
    onLog: (text) => log.current?.(text),
    onWorkingChange: setWorkingAction,
    getLatestGuard: () => latestGuard.current,
  }));
  return (
    <Disclosure id="draw-head-jog" title="移动激光头" summary={guard.disabled ? guard.shortSummary : "激光不亮"} open={open} onOpenChange={onOpenChange}>
      {guard.disabled && <p className="m-gnote is-warn" id="draw-jog-reason" role="status">{guard.reason}</p>}
      <CardBlock className="m-draw-jog">
        <div role="group" aria-label="移动方向">
          {MOVES.map(({ key, area, arrow, axis, dx, dy }) => (
            <Button key={key} id={`draw-jog-${key}`} style={{ gridArea: area }} disabled={guard.disabled}
              aria-label={`往 ${axis} 移动 ${step} 毫米`} onClick={() => void run({ kind: "jog", dxUnit: dx, dyUnit: dy, stepMm: step }, guard)}>
              {arrow} {step} mm
            </Button>
          ))}
        </div>
        <Segmented id="draw-jog-step" size="sm" label="每次移动多少毫米" value={step} disabled={guard.disabled} onChange={setStep}
          options={WORKBENCH_JOG_STEPS_MM.map((mm) => ({ value: mm, label: `${mm}` }))} />
        <div>
          {ACTIONS.map(([kind, id, label]) => {
            const blocked = guard.disabled || (kind === "home" && guard.homingDisabled);
            return <Button key={kind} size="sm" id={`draw-jog-${id}`} disabled={blocked}
              title={!guard.disabled && blocked ? guard.homingReason : undefined} onClick={() => void run({ kind }, guard)}>{label}</Button>;
          })}
        </div>
      </CardBlock>
      <p className="m-gnote">每次移动都会先问一遍。{!guard.disabled && guard.homingDisabled ? "这台机器没开机械回零，用箭头移过去再点“设为起点”就行。" : ""}</p>
    </Disclosure>
  );
}
