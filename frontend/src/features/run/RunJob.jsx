import React, { useEffect, useState } from "react";
import { Box, Camera, Download, Link2, Pause, Play, Scan, SlidersHorizontal, Square } from "lucide-react";
import { useLiveOverride } from "../../engrave/useLiveOverride.js";
import { useBurnArt } from "../../materials/useBurnArt.js";
import { resolveLiveOverrideTarget, LIVE_OVERRIDE_ACTIONS } from "../../shared/device/registrationState.js";
import { emitDeviceLog } from "../../shared/device/deviceConnection.js";
import { formatControllerOverrideText } from "../../shared/engrave/workbenchParams.js";
import { workflowDetails } from "../../shared/job/approvalState.js";
import { Button, Disclosure, PreviewBox, ProgressBar, RollingNumber } from "../../ui/index.js";

function WorkPicture({ work, details, onTwin, framing }) {
  const source = work?.thumbPath || details?.previewPath || "";
  const art = useBurnArt({ source, material: work?.material || "", maxSize: 900 });
  return (
    <PreviewBox className="m-run-picture">
      {framing ? <div className="m-run-frame" aria-hidden="true"><Scan size={42} /></div> : art.url && art.source === source ? (
        <div className="m-run-slab" style={{
          backgroundImage: work?.material ? `url("${work.look.texture}")` : undefined,
          aspectRatio: `${art.width} / ${art.height}`,
        }}>
          <img src={art.url} alt="作品预览" style={{ mixBlendMode: art.blend }} />
        </div>
      ) : <span>{art.loading ? "正在读取预览…" : "暂无作品预览"}</span>}
      {onTwin && <Button size="sm" icon={<Box />} onClick={onTwin}>立体看看</Button>}
    </PreviewBox>
  );
}

function Tune({ override }) {
  const { liveOverrideState, busyAction, error, sendOverride } = override;
  return (
    <div className="m-run-tune" role="group" aria-label="实时功率与速度">
      {["power", "feed"].map(kind => (
        <div key={kind}>
          <b>{kind === "power" ? "功率" : "速度"}</b>
          {[["minus_10", "−10%"], ["reset", "100%"], ["plus_10", "+10%"]].map(([suffix, label]) => {
            const action = `${kind}_override_${suffix}`;
            return <Button key={action} disabled={Boolean(busyAction)} aria-label={LIVE_OVERRIDE_ACTIONS[action]}
              onClick={() => void sendOverride(action)}>{label}</Button>;
          })}
        </div>
      ))}
      <small>{formatControllerOverrideText(liveOverrideState) || "当前倍率未知"}</small>
      {error && <p role="alert" className="m-run-warning">{error}</p>}
    </div>
  );
}

function FramingActions({ view, state, index }) {
  const { busy, controlFraming } = state;
  return (
    <div className="m-run-row">
      {view.paused ? (
        <Button disabled={busy} id={`job-progress-resume-${index}`} icon={<Play />}
          onClick={() => controlFraming(view, "resume")}>接着走</Button>
      ) : (
        <Button disabled={busy} id={`job-progress-pause-${index}`} icon={<Pause />}
          onClick={() => controlFraming(view, "pause")}>暂停</Button>
      )}
      <Button disabled={busy} id={`job-progress-stop-framing-${index}`} icon={<Square />}
        onClick={() => controlFraming(view, "stop_framing")}>停止走边框</Button>
    </div>
  );
}

export function RunJob({ view, index, work, machineName = "", autoTuneNonce = 0, state, compact, shortId, send, dryRun, onCamera, onTwin, onOpenConnection, children }) {
  const [tuning, setTuning] = useState(false);
  const { jobId, workflowId, framing, stateUnknown } = view;
  const stale = Boolean(state.error || stateUnknown);
  const details = work ? workflowDetails(work.workflow) : null;
  const current = send.activeWorkflowId === workflowId && send.isJobActive;
  const progress = current ? send.sendProgress : work?.workflow.send_result;
  const sd = progress?.mode === "sd_offline";
  const target = resolveLiveOverrideTarget({
    activeJobs: [view], currentWorkflow: view, requireWorkflowMatch: true,
  });
  const override = useLiveOverride({
    explicitTarget: target, sendProgress: progress, overlayStatus: stale || !view.canCancel ? "pending" : "running", onLog: emitDeviceLog,
  });
  const allowTune = !stale && !framing && override.canOverride && Boolean(view.mode);
  useEffect(() => {
    if (autoTuneNonce > 0 && allowTune) setTuning(true);
  }, [autoTuneNonce, allowTune]);
  const twin = onTwin && workflowId && !framing
    ? () => onTwin(work?.workflow || { workflow_id: workflowId, status: "sending" }) : null;
  const name = framing ? view.phaseText : work?.name || (workflowId ? "未命名任务" : "设备操作");
  const machineDisplay = (compact ? [machineName, view.target].filter(Boolean).join(" · ") : machineName || view.target) || "设备未知";
  const subtitleParts = framing
    ? [machineDisplay]
    : [details?.material, details?.size, machineDisplay].filter(Boolean);
  const rawConnInfo = [view.mode, view.target || "设备未知"].filter(Boolean).join(" · ");

  return (
    <section
      className={`m-run-card${compact ? " m-run-compact" : ""}`}
      id={`job-progress-item-${index}`}
      title={`任务标识：${workflowId || jobId}`}
    >
      {!compact && !stateUnknown && (workflowId || framing) && <WorkPicture work={work} details={details} framing={framing} onTwin={twin} />}
      <div className="m-run-name">
        <b>{stateUnknown ? "停机结果未确认" : stale && framing ? "走边框状态未知" : name}</b>
        {framing && !stale && <div className="m-run-sub">激光没亮，只是走一圈给你看。</div>}
        {subtitleParts.length > 0 && <div className="m-run-sub">{subtitleParts.join(" · ")}</div>}
      </div>
      {!dryRun && progress?.dry_run === true && <strong className="m-run-dry">空跑，不出光</strong>}
      {stateUnknown && <div role="alert" className="m-run-warning">
        请到机器旁检查，确认激光已熄灭、激光头停稳。必要时按实体急停。
        {!view.canAcknowledgeStop && "请在电脑端确认停稳。"}
      </div>}
      <div className="m-run-progress">
        {!stale && view.percent !== null && <ProgressBar value={view.percent} status={view.paused ? "paused" : "active"} />}
        <div className="m-run-times m-num">
          {!stale && <span>{view.elapsedText}</span>}
          <RollingNumber
            as="b"
            id={`job-progress-percent-${index}`}
            text={stale ? "进度未知" : view.percentText}
            direction="up"
            animate={!stale && view.percent !== null}
          />
          {!stale && (
            <RollingNumber
              as="span"
              text={view.remainingText || "剩余时间未知"}
              direction="down"
              animate={!stale && Boolean(view.remainingText)}
            />
          )}
        </div>
        {!stale && view.layerText && <div className="m-run-layer" id={`job-progress-layer-${index}`}>{view.layerText}</div>}
      </div>
      {view.canControlFraming && <FramingActions view={view} state={state} index={index} />}
      {!framing && (
        <>
          {view.canCancel && (
            <>
              <div className="m-run-buttons">
                {compact ? (
                  <>
                    <Button variant="ghost" className="m-run-stop-btn" disabled={state.busy} onClick={() => state.cancel(view)}
                      id={`job-progress-cancel-${index}`} icon={<Square />}>停下来</Button>
                    <Button variant="ghost" aria-expanded={allowTune && tuning} disabled={!allowTune}
                      title={!allowTune ? "仅能微调正在流式发送的任务" : undefined}
                      onClick={() => setTuning(!tuning)} icon={<SlidersHorizontal />}>微调</Button>
                    <Button variant="ghost" disabled={!onCamera} title={!onCamera ? "当前无法打开摄像头" : undefined}
                      icon={<Camera />} onClick={onCamera}>看画面</Button>
                  </>
                ) : (
                  <>
                    <Button variant="ghost" aria-expanded={allowTune && tuning} disabled={!allowTune}
                      title={!allowTune ? "仅能微调正在流式发送的任务" : undefined}
                      onClick={() => setTuning(!tuning)} icon={<SlidersHorizontal />}>微调</Button>
                    <Button variant="ghost" className="m-run-stop-btn" disabled={state.busy} onClick={() => state.cancel(view)}
                      id={`job-progress-cancel-${index}`} icon={<Square />}>停下来</Button>
                    <Button variant="ghost" disabled={!onCamera} title={!onCamera ? "当前无法打开摄像头" : undefined}
                      icon={<Camera />} onClick={onCamera}>看画面</Button>
                  </>
                )}
              </div>
              {(!compact || sd) && (
                <small className="m-run-note">
                  {sd ? "SD 卡任务停下后不能续刻" : "只停这条任务。停稳后会尝试记住刻到哪，材料别挪动。"}
                </small>
              )}
              {tuning && allowTune && <Tune override={override} />}
            </>
          )}
        </>
      )}
      {view.cancelHint && <small className="m-run-note">{view.cancelHint}</small>}
      {children}
      <div className="m-run-more">
        <Disclosure
          id={`job-progress-more-${index}`}
          title="更多"
          keepMounted
        >
          <dl className="m-run-more-kv">
            {!stale && (
              <>
                <dt>进度细节</dt>
                <dd className="m-num">{!framing ? `${view.phaseText} · ` : ""}{view.linesText}</dd>
              </>
            )}
            <dt>设备地址</dt>
            <dd className="m-num">{rawConnInfo}</dd>
            <dt>任务编号</dt>
            <dd className="m-mono">{shortId}</dd>
          </dl>
          <div className="m-run-more-actions">
            {compact && twin && <Button size="sm" icon={<Box />} onClick={twin}>立体看看</Button>}
            {!framing && workflowId && (
              <Button size="sm" variant="sec" disabled={state.busy || state.downloading}
                onClick={() => state.downloadGcode(view)} id={`job-progress-gcode-${index}`} icon={<Download />}>
                导出 G 码文件
              </Button>
            )}
            {onOpenConnection && (
              <Button size="sm" variant="ghost" icon={<Link2 />} onClick={onOpenConnection}>
                连接设置
              </Button>
            )}
          </div>
        </Disclosure>
      </div>
    </section>
  );
}
