import React, { useCallback, useEffect, useState } from "react";
import { ChevronDown, Download, OctagonX, Pause, Play, Square } from "lucide-react";
import { getCurrentDialog, showConfirm, showEstopResult } from "../appDialog.js";
import { announceEstopPressed, beginEstopRun } from "../estopBus.js";
import { usePhoneLandscape } from "../phoneLayout.js";
import { estopResultTargets, estopTargetFromDescription, jobEstopContext } from "../globalEstop.js";
import { sendEstopRequest, trackEstop } from "../usePageEstop.js";
import { formatLiveMachineMetrics } from "../state/hardwareStatus.js";
import { dockPillText, estopPayload } from "../jobProgressState.js";
import { useActiveJobs } from "../jobs/useActiveJobs.js";

function shortTaskId(id) {
  const raw = String(id || "");
  if (raw.length <= 22) return raw;
  return `${raw.slice(0, 10)}…${raw.slice(-8)}`;
}

// 激光任务进度浮层（2026-11-02 用户决定）：数据与控制由 jobs/useActiveJobs.js 提供（App 级挂一次），
// 本组件仅负责展示与旧界面浮层急停按钮。

const MINIMIZED_KEY = "moss_job_dock_minimized";

function readMinimized() {
  try {
    return globalThis.localStorage?.getItem(MINIMIZED_KEY) === "1";
  } catch {
    return false;
  }
}

function writeMinimized(value) {
  try {
    globalThis.localStorage?.setItem(MINIMIZED_KEY, value ? "1" : "0");
  } catch {
    /* 存储不可用时只是不记忆折叠状态 */
  }
}

export function JobProgressDock({
  activeJobCount = null,
  activeJobsState = null,
  liveMachineStatus = null,
  onJobsChange = null,
  onAirAlertsChange = null,
} = {}) {
  const localState = useActiveJobs({
    activeJobCount,
    enabled: !activeJobsState,
  });
  const state = activeJobsState || localState;
  const {
    jobs: views,
    airAlerts,
    error,
    lingering,
    busy,
    downloading,
    note,
    setNote,
    cancel,
    controlFraming,
    acknowledgeStop,
    acknowledgeAirOff,
    downloadGcode: download,
  } = state;

  const [savedMinimized, setSavedMinimized] = useState(readMinimized);
  // 手机横放时展开的浮层会盖住大半个页面：默认收成胶囊，展开只管这一次，不改记住的偏好
  const short = usePhoneLandscape();
  const [shortExpanded, setShortExpanded] = useState(false);
  const minimized = short ? !shortExpanded : savedMinimized;

  useEffect(() => {
    if (typeof onJobsChange === "function") {
      onJobsChange(views);
    }
  }, [views, onJobsChange]);

  useEffect(() => {
    if (typeof onAirAlertsChange === "function") {
      onAirAlertsChange(airAlerts);
    }
  }, [airAlerts, onAirAlertsChange]);

  const toggleMinimized = useCallback(() => {
    if (short) {
      setShortExpanded((value) => !value);
      return;
    }
    setSavedMinimized((value) => {
      writeMinimized(!value);
      return !value;
    });
  }, [short]);

  // 浮层的小字会随任务消失或收成胶囊，没停住必须弹出来
  const reportEstop = useCallback((res, run, context) => {
    const sent = Boolean(res?.ok && res?.data?.success);
    const reason = res?.data?.result || "请用实体急停";
    setNote(sent ? "已发出急停指令，请到设备旁确认已停" : `急停失败：${reason}`);
    // 已发送只留小字，不多一步关闭；但若上一次的失败提示还开着，要用新结果顶替它
    if (sent && !getCurrentDialog()?.estop) return;
    void showEstopResult(
      sent
        ? "急停 0x18 已发出，停止尚未确认。请到设备旁确认机器已停；必要时按实体急停。"
        : `${reason}。请立即使用实体急停，并检查设备连接。`,
      {
        run,
        title: sent ? "已发送急停" : "急停未确认",
        tone: sent ? "warning" : "error",
        target: estopResultTargets(context),
      },
    );
  }, [setNote]);

  const estop = useCallback(async (view) => {
    if (!view.canEstop) {
      await showEstopResult("这条任务缺少任务编号，请直接用机器上的实体急停。", { run: beginEstopRun(), title: "无法急停", tone: "error" });
      return;
    }
    const ok = await showConfirm(
      "急停会立刻向设备发实时软复位（0x18）：立即停止，但可能丢步，之后需要重新回零再加工。",
      { title: "急停？", danger: true, confirmsEstop: true, confirmText: "急停" },
    );
    if (!ok) return;
    // 急停不进入 busy：取消 / 确认停稳等请求挂起时也必须能立即再发 0x18
    setNote("");
    announceEstopPressed();
    const run = beginEstopRun();
    const res = await trackEstop(() => sendEstopRequest("/api/safe-action", estopPayload(view)));
    // 请求成功只证明实时指令已写出，不证明物理停机
    reportEstop(res, run, jobEstopContext(view.jobId, view.target));
  }, [reportEstop, setNote]);

  const estopExternal = useCallback(async () => {
    // 只认后端报告的正在运行的那台，绝不按表单里填的地址发
    const targetArgs = estopTargetFromDescription(liveMachineStatus?.target_key);
    if (!targetArgs) {
      await showEstopResult("当前未获取到设备连接地址，请立即使用机器上的实体急停。", { run: beginEstopRun(), title: "无法急停", tone: "error" });
      return;
    }
    const ok = await showConfirm(
      "急停会立刻向当前连接的激光机发送实时软复位（0x18）：立即停止，但可能丢步，之后需要重新回零再加工。",
      { title: "急停？", danger: true, confirmsEstop: true, confirmText: "急停" },
    );
    if (!ok) return;
    setNote("");
    announceEstopPressed();
    const run = beginEstopRun();
    const res = await trackEstop(() => sendEstopRequest("/api/safe-action", { action: "emergency_stop", confirmed: true, ...targetArgs }));
    reportEstop(res, run, { target: targetArgs });
  }, [liveMachineStatus?.target_key, reportEstop, setNote]);

  const hasAirAlerts = airAlerts.length > 0;
  const hasViews = views.length > 0;
  const hasExternalLive = !hasViews && Boolean(liveMachineStatus?.non_idle && !liveMachineStatus?.local_active);
  const visible = hasViews || hasAirAlerts || hasExternalLive;
  if (!visible && !lingering) return null;

  const externalPillText = hasExternalLive
    ? `激光机 · ${liveMachineStatus.label_zh || liveMachineStatus.state}`
    : "";
  const pillText = hasViews || hasAirAlerts
    ? dockPillText(views, airAlerts)
    : hasExternalLive
      ? externalPillText
      : "已结束";
  const single = views.length === 1 ? views[0] : null;

  if (minimized && !hasAirAlerts) {
    return (
      <div className="job-dock job-dock--pill" id="job-progress-pill">
        <button type="button" className="job-dock-pill-main" onClick={toggleMinimized} id="job-progress-pill-open" title="展开雕刻任务面板">
          <span className="job-dock-pill-dot" aria-hidden="true" />
          <span className="job-dock-pill-text" id="job-progress-pill-text">{pillText}</span>
        </button>
        {short && single && (single.framing ? single.canControlFraming : single.canCancel) ? (
          <button
            type="button"
            className="job-dock-pill-cancel"
            disabled={busy}
            onClick={() => (single.framing ? controlFraming(single, "stop_framing") : cancel(single))}
            id="job-progress-pill-cancel"
          >
            {single.framing ? "停止" : "取消"}
          </button>
        ) : null}
        {single && single.canEstop ? (
          <button
            type="button"
            className="job-dock-pill-estop"
            onClick={() => estop(single)}
            id="job-progress-pill-estop"
            title="急停（0x18 实时软复位）"
          >
            <OctagonX size={14} />
          </button>
        ) : hasExternalLive ? (
          <button
            type="button"
            className="job-dock-pill-estop"
            onClick={() => void estopExternal()}
            id="job-progress-pill-estop"
            title="急停（0x18 实时软复位）"
          >
            <OctagonX size={14} />
          </button>
        ) : null}
      </div>
    );
  }

  const externalMetrics = hasExternalLive ? formatLiveMachineMetrics(liveMachineStatus) : "";
  const externalSdPercent = hasExternalLive && Number.isFinite(liveMachineStatus?.sd_percent)
    ? Math.max(0, Math.min(100, Number(liveMachineStatus.sd_percent)))
    : null;

  return (
    <div className="job-dock" id="job-progress-dock" role="region" aria-label="激光雕刻任务">
      <div className="job-dock-h">
        <span className="job-dock-title">
          {hasExternalLive ? "激光机实时动态" : `激光任务${hasViews ? `（${views.length}）` : ""}`}
        </span>
        {!hasAirAlerts ? (
          <button type="button" className="job-dock-icon" onClick={toggleMinimized} id="job-progress-minimize" title="收成小胶囊">
            <ChevronDown size={14} />
          </button>
        ) : null}
      </div>

      <div className="job-dock-scroll" id="job-progress-scroll">
        {!hasViews && !hasAirAlerts && !hasExternalLive && (
          <p className="job-dock-note">任务已从运行列表消失：可能已完成、已取消或已失败，请到工作台或记录里查看结果。</p>
        )}
        {error && <p className="job-dock-warn">{error}</p>}

        {hasExternalLive ? (
          <div className="job-dock-item" id="job-external-live-card">
            <div className="job-dock-item-h">
              <span className="job-dock-percent" id="job-external-live-state">
                {externalSdPercent !== null ? `${Math.round(externalSdPercent)}%` : (liveMachineStatus.label_zh || liveMachineStatus.state)}
              </span>
              <span className="job-dock-phase">
                {externalSdPercent !== null ? (liveMachineStatus.label_zh || "SD 脱机加工中") : `控制器 ${liveMachineStatus.state}`}
              </span>
            </div>
            {externalSdPercent !== null ? (
              <div className="job-dock-bar" aria-hidden="true">
                <div className="job-dock-bar-fill" style={{ width: `${externalSdPercent}%` }} />
              </div>
            ) : null}
            {externalMetrics ? (
              <div className="job-dock-meta mono" id="job-external-live-metrics">
                <span>{externalMetrics}</span>
              </div>
            ) : null}
            {liveMachineStatus.target_key ? (
              <div className="job-dock-meta">
                <span className="mono">{liveMachineStatus.target_key}</span>
                {liveMachineStatus.sd_path ? <span className="mono">{liveMachineStatus.sd_path}</span> : null}
              </div>
            ) : null}
            {liveMachineStatus.busy && externalSdPercent === null ? (
              <p className="job-dock-note">
                其他设备正在控制此激光机，仅同步实时坐标、速度与出光功率。
              </p>
            ) : null}
          </div>
        ) : null}

        {airAlerts.map((alert, index) => (
          <div className="job-dock-air-alert" key={`air-${alert.jobId}-${index}`} id={`job-air-off-alert-${index}`} role="alert">
            <div className="job-dock-air-head">
              <strong>请手动关闭气泵</strong>
              {alert.target ? <span className="mono">{alert.target}</span> : null}
            </div>
            <p className="job-dock-air-text">{alert.hint}</p>
            {alert.canAcknowledge ? (
              <button
                type="button"
                className="btn btn-primary job-dock-air-btn"
                id={`job-air-off-ack-${index}`}
                disabled={busy}
                onClick={() => acknowledgeAirOff(alert)}
              >
                我已关闭气泵
              </button>
            ) : null}
          </div>
        ))}

        {views.map((view, index) => (
          <div className="job-dock-item" key={`${view.jobId || view.workflowId}-${index}`} id={`job-progress-item-${index}`}>
            <div className="job-dock-item-h">
              <span className="job-dock-percent" id={`job-progress-percent-${index}`}>{view.percentText}</span>
              <span className="job-dock-phase">{view.phaseText}</span>
            </div>
            <div className="job-dock-bar" aria-hidden="true">
              <div className="job-dock-bar-fill" style={{ width: `${view.unknown ? 0 : view.percent}%` }} />
            </div>
            {view.layerText ? (
              <div className="job-dock-layer" id={`job-progress-layer-${index}`}>
                {view.layerText}
              </div>
            ) : null}
            <div className="job-dock-meta">
              <span>{view.linesText}</span>
              <span>{view.elapsedText}</span>
              {view.remainingText && <span>{view.remainingText}</span>}
            </div>
            <div className="job-dock-meta">
              {view.target && <span className="mono">{view.target}</span>}
              {view.mode && <span>{view.mode}</span>}
              <span className="mono" title={`任务标识：${view.workflowId || view.jobId}`}>
                {shortTaskId(view.workflowId || view.jobId)}
              </span>
            </div>
            <div className="job-dock-actions">
              {view.framing ? (
                view.canControlFraming && (
                  <>
                    {view.paused ? (
                      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "resume")} id={`job-progress-resume-${index}`}>
                        <Play size={13} /> 继续
                      </button>
                    ) : (
                      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "pause")} id={`job-progress-pause-${index}`}>
                        <Pause size={13} /> 暂停
                      </button>
                    )}
                    <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => controlFraming(view, "stop_framing")} id={`job-progress-stop-framing-${index}`}>
                      <Square size={13} /> 停止走边框
                    </button>
                  </>
                )
              ) : (
                <>
                  {view.workflowId ? (
                    <button type="button" className="btn btn-ghost" disabled={busy || downloading} onClick={() => download(view)} id={`job-progress-gcode-${index}`}>
                      <Download size={13} /> G-code
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="btn btn-ghost"
                    disabled={busy || !view.canCancel}
                    title={!view.canCancel && view.cancelHint ? view.cancelHint : undefined}
                    onClick={() => cancel(view)}
                    id={`job-progress-cancel-${index}`}
                  >
                    <Square size={13} /> 取消（记断点）
                  </button>
                </>
              )}
              {(view.canAcknowledgeStop ?? (view.unknown && Boolean(view.jobId))) && (
                <button
                  type="button"
                  className="btn btn-ghost"
                  disabled={busy}
                  onClick={() => acknowledgeStop(view)}
                  id={`job-progress-ack-${index}`}
                >
                  已确认停稳
                </button>
              )}
            </div>
            {view.cancelHint && <p className="job-dock-note">{view.cancelHint}</p>}
          </div>
        ))}

        {note && <p className="job-dock-note" role="status" id="job-progress-note">{note}</p>}
      </div>

      {views.some((view) => view.canEstop !== false) ? (
        <div className="job-dock-estop-bar" id="job-progress-estop-bar">
          {views.map((view, index) => (
            view.canEstop === false ? null : (
              <button
                key={`estop-${view.jobId || view.workflowId}-${index}`}
                type="button"
                className="btn btn-danger"
                onClick={() => estop(view)}
                id={`job-progress-estop-${index}`}
              >
                <OctagonX size={13} />
                {views.length > 1
                  ? `急停（${view.target || shortTaskId(view.workflowId || view.jobId)}）`
                  : "急停"}
              </button>
            )
          ))}
        </div>
      ) : hasExternalLive ? (
        <div className="job-dock-estop-bar" id="job-progress-estop-bar">
          <button
            type="button"
            className="btn btn-danger"
            onClick={() => void estopExternal()}
            id="job-external-estop"
          >
            <OctagonX size={13} />
            急停
          </button>
        </div>
      ) : null}
    </div>
  );
}
