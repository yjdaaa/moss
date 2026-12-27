import React, { useRef, useState } from "react";
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Crosshair } from "lucide-react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { Button, Group, Row, Segmented, Sheet } from "../../ui/index.js";
import { connectedTargetMismatch, emitDeviceLog } from "../../shared/device/deviceConnection.js";
import {
  WORKBENCH_JOG_STEPS_MM,
  createHeadSafeActionRunner,
  resolveHeadJogGuard,
} from "../../shared/device/registrationState.js";

const moves = [
  ["y-plus", "up", ArrowUp, "上", 0, 1],
  ["x-minus", "left", ArrowLeft, "左", -1, 0],
  ["x-plus", "right", ArrowRight, "右", 1, 0],
  ["y-minus", "down", ArrowDown, "下", 0, -1],
];
const actions = [
  ["set_origin", "set-origin", "把这里当成起点"],
  ["return_origin", "return-origin", "回到起点"],
  ["home", "home", "回机械零点"],
  ["unlock", "unlock", "解除报警"],
];

export function positionText(coords) {
  if (!Number.isFinite(coords?.[0]) || !Number.isFinite(coords?.[1])) return "未知";
  return `X ${coords[0].toFixed(2)}   Y ${coords[1].toFixed(2)} mm`;
}

export function JogSheet({ open, onClose, onOpenConnection, ...state }) {
  const [step, setStep] = useState(1);
  const [workingAction, setWorkingAction] = useState("");
  const latest = useRef(null);
  latest.current = resolveHeadJogGuard(state);
  const guard = resolveHeadJogGuard({ ...state, workingAction });
  const [run] = useState(() => {
    // 执行器拿到同步锁后才报告本次动作。只有标了方向和距离的单步按钮本身表示确认。
    let kind;
    return createHeadSafeActionRunner({
      onWorkingChange: (action) => { kind = action; setWorkingAction(action); },
      confirmFn: (message, options) => kind === "jog" || showConfirm(message, options),
      getLatestGuard: () => latest.current,
      postFn: postJson,
      alertFn: showAlert,
      onLog: (text, level) => emitDeviceLog("SAFE", text, level),
    });
  });
  const live = state.connectionStatus?.connected && !connectedTargetMismatch(state.connectionStatus, state.connectionForm)
    ? state.connectionStatus.liveStatus : null;
  const useWork = positionText(live?.wpos) !== "未知";
  const needsConnection = ["unconfigured", "unprobed", "disconnected", "connected_elsewhere"].includes(guard.code);
  return (
    <Sheet open={open} title="移动激光头" id="laser-jog" className="m-laser-sheet" size="sm"
      onClose={onClose} canClose={!workingAction} closeLabel="完成" headerRight={null}>
      <div className="m-jog-board">
        <Crosshair aria-hidden="true" />
        <span>{useWork ? "工作坐标" : "机器坐标"}</span>
        <b className="m-num">{positionText(useWork ? live.wpos : live?.mpos)}</b>
      </div>
      <p className="m-gnote" id="laser-jog-reason" role="status">
        {guard.reason || "看着机器，确认周围没有障碍。点一次就移动一步，激光不亮。"}
      </p>
      {needsConnection && <Button onClick={onOpenConnection}>修改连接</Button>}
      <div className="m-jog-controls">
        <div className="m-jog-pad" role="group" aria-label="移动方向">
          {moves.map(([id, area, Icon, dir, dxUnit, dyUnit]) => (
            <Button key={id} id={`laser-jog-${id}`} style={{ gridArea: area }} disabled={guard.disabled}
              onClick={() => void run({ kind: "jog", dxUnit, dyUnit, stepMm: step }, guard)}>
              <Icon aria-hidden="true" />向{dir} {step} mm
            </Button>
          ))}
        </div>
        <div className="m-jog-step-wrap">
          <span className="m-jog-step-label">每次移动（mm）</span>
          <Segmented label="每次移动多少毫米" id="laser-jog-step" value={step} disabled={guard.disabled}
            onChange={setStep} options={WORKBENCH_JOG_STEPS_MM.map((mm) => ({ value: mm, label: String(mm) }))} />
        </div>
      </div>
      <Group note="解除报警后，位置可能不准，请重新对准。两点对位和低功率点射在作品的「更多设置」里。">
        {actions.map(([kind, id, title]) => (
          <Row key={kind} id={`laser-jog-${id}`} title={title} chevron
            disabled={guard.disabled || (kind === "home" && guard.homingDisabled)}
            disabledReason={kind === "home" ? guard.homingReason : ""}
            onClick={() => void run({ kind }, guard)} />
        ))}
      </Group>
    </Sheet>
  );
}
