import React, { useEffect, useId } from "react";
import { createPortal } from "react-dom";
import { Check, CircleAlert, Cpu, Flame, UploadCloud } from "lucide-react";
import { getSendOverlayStage } from "../state/statusNormalize.js";
import { Button, EstopButton, LinkButton, ProgressBar, Sheet } from "../ui/index.js";

const steps = [["校验", Check], ["生成", Cpu], ["传输", UploadCloud], ["执行", Flame]];

export function SendOverlay(props) {
  return props.visible ? <SendOverlayDialog {...props} /> : null;
}

function SendOverlayDialog({
  run, taskId, status, onCancel, onClose, progress, target, dryRunStatus,
  onEmergencyStop, cancelLabel = "取消任务", badge, safetyNotice, keepEmergencyStop, unknown,
}) {
  const stage = getSendOverlayStage(status);
  const id = useId();
  const register = run?.register;
  useEffect(() => register?.(id), [id, register]);
  if (run && (!run.expanded || !run.showSend || run.tracking.at(-1) !== id)) return null;

  const emergency = onEmergencyStop && (!stage.terminal || keepEmergencyStop);
  const estop = emergency && <EstopButton className="m-ui m-send-estop" id="send-estop" onClick={() => onEmergencyStop()} />;
  const canHide = Boolean(run) && !stage.terminal;
  const pct = !unknown && progress?.total > 0 && Number.isFinite(progress.sent) ? Math.min(100, Math.round(progress.sent / progress.total * 100)) : null;
  return (
    <>
      <Sheet open id="send-overlay" layer="send" size="sm" className="m-request m-send show"
        canClose={canHide || stage.terminal} onClose={stage.terminal ? onClose : run?.hide}
        headerLeft={canHide ? <LinkButton onClick={run.hide}>收起</LinkButton> : null}
        headerRight={null} title={<span id="send-title">{badge ? `${badge} · ` : ""}{unknown ? "状态未知" : stage.title}</span>}
        footer={<>
          {run?.tracking.length > 1 && <Button onClick={run.cycleSend}>另一条发送</Button>}
          {run?.hasDetail && <Button onClick={() => run.setShowSend(false)}>查看任务</Button>}
          {stage.terminal ? <Button variant="pri" onClick={onClose}>关闭窗口</Button>
            : <Button id="send-cancel" onClick={onCancel}>{cancelLabel}</Button>}
        </>}>
        {dryRunStatus?.enabled && <strong className="m-run-dry">空跑，不出光</strong>}
        {safetyNotice && <div className="m-run-warning" role="alert">{safetyNotice}</div>}
        <div className="m-send-progress">
          <b id="send-core">{unknown ? "进度未知" : stage.label}{pct !== null && ` · ${pct}%`}</b>
          <ProgressBar value={pct} indeterminate={pct === null && !stage.terminal}
            status={stage.isError ? "error" : "active"} />
          <span>{[progress?.target || target, taskId].filter(Boolean).join(" · ")}</span>
          {pct !== null && <span>已确认 {progress.sent} / {progress.total} 行</span>}
        </div>
        {!unknown && <div className="m-send-stages">
          {steps.map(([label, Icon], i) => {
            const failed = stage.isError && i === stage.step;
            const Symbol = failed ? CircleAlert : Icon;
            return <div id={`st-${i}`} key={label} data-active={stage.isSuccess || i <= stage.step}
              data-failed={failed}><Symbol />{label}</div>;
          })}
        </div>}
        <p id="send-status-desc" data-status={stage.normalized}>
          {unknown ? "请到机器旁核实实际状态" : stage.terminal ? stage.isSuccess ? "本次刀路已全部下发完成" : "请在机器旁核实实际状态"
            : "正在与控制器通信，请勿关闭页面"}
        </p>
        {emergency && <p>右上角急停通过实时通道发送 0x18，不能替代机器上的实体急停。</p>}
      </Sheet>
      {estop && (typeof document !== "undefined" && document.body ? createPortal(estop, document.body) : estop)}
    </>
  );
}
