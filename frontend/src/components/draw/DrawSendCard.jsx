import React, { useState } from "react";
import { Download } from "lucide-react";
import { DrawFeedback } from "../../features/draw/DrawFeedback.jsx";
import { DrawJog } from "../../features/draw/DrawJog.jsx";
import { DrawLiveOverride } from "../../features/draw/DrawLiveOverride.jsx";
import { DrawRegistration } from "../../features/draw/DrawRegistration.jsx";
import { ORIGIN_LABELS, drawOriginKind } from "../../features/draw/drawFormat.js";
import { drawTargetMissingText } from "../../shared/engrave/drawConnection.js";
import {
  canResumeJob,
  formatResumeActionLabel,
  getDryRunResumeBlockedMessage,
  sendProgressFromResult,
} from "../../shared/job/estopResumeState.js";
import { readFoldOpen, writeFoldOpen } from "../../shared/lib/foldState.js";
import { materialLook } from "../../materials/materialLook.js";
import { useBurnArt } from "../../materials/useBurnArt.js";
import { REGISTRATION_DRAW_SESSION_KEY, drawOriginNote, resolveLiveOverrideTarget } from "../../shared/device/registrationState.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { Button, CardBlock, Disclosure, Group, ProgressBar, Row, Switch, Warn } from "../../ui/index.js";
import { OriginBadge } from "../OriginBadge.jsx";
import { PreviewImage } from "./PreviewImage.jsx";

const JOG_FOLD = "draw-head-jog";

function DrawBurn({ source, material }) {
  const burn = useBurnArt({ source, material });
  if (!burn.url || burn.source !== source) return burn.failed ? <p className="m-gnote">效果图没加载出来，可以看下面的原始刀路。</p> : null;
  return <div id="draw-burn" style={{ backgroundImage: `url(${materialLook(material).texture})` }}>
    <img alt="材料上的雕刻效果" src={burn.url} style={{ mixBlendMode: burn.blend }} />
  </div>;
}

/** 移动激光头与两点对位相邻摆放：对位时要先移头，“去移动”直接展开上面那一块。 */
function DrawAlign({ registration, ...jog }) {
  const [open, setOpen] = useState(() => readFoldOpen(JOG_FOLD, false));
  const toggle = (next) => {
    setOpen(next);
    writeFoldOpen(JOG_FOLD, next);
  };
  const openJog = () => {
    toggle(true);
    document.getElementById(JOG_FOLD)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  };
  return <Group>
    <DrawJog {...jog} open={open} onOpenChange={toggle} />
    {registration && <DrawRegistration {...registration} onOpenJog={openJog} />}
  </Group>;
}

const ACTIVE_STATUSES = ["sending", "running", "preparing", "awaiting_completion"];

/**
 * 判断画板当前任务是否应显示「取消任务」按钮：
 * - 状态为运行态（`sending` / `running` / `preparing` / `awaiting_completion`）或明确 `unknown`；
 * - 或发送/续雕请求返回 HTTP 0 / 轮询失联（`jobStatusUnknown === true`）：状态未知时保留取消入口；
 * - 或后端活动任务表 `activeJobs`（含严格模式审批刚放行启动的任务）已包含当前 `workflowId`。
 */
export function isDrawJobActive({ result = null, workflowId = "", jobStatusUnknown = false, activeJobs = [] } = {}) {
  const status = result?.result?.status;
  if (ACTIVE_STATUSES.includes(status) || status === "unknown") return true;
  if (jobStatusUnknown && Boolean(workflowId)) return true;
  if (
    workflowId
    && Array.isArray(activeJobs)
    && activeJobs.some((job) => (job?.workflowId || job?.workflow_id || job?.jobId || job?.job_id) === workflowId)
  ) {
    return true;
  }
  return false;
}

/**
 * 当前最该看的一条提示（r49 布局）：旧预览 > 没设连接目标 > 不可发送；都没有时为 null。
 * 开刻前激光头放哪另起一行（`#draw-origin-note`），不和警告挤在一起。
 */
export function drawSendNotice({ canActOnWorkflow, previewStale, hostReady, summaryAllowsSend, form, externalReason = "" }) {
  if (externalReason) {
    return {
      id: "draw-external-busy-notice",
      tone: "warn",
      text: externalReason,
    };
  }
  if (previewStale) {
    return {
      id: "draw-stale-notice",
      tone: "warn",
      text: "图案或设置改过，下面还是上一版。预览更新后才能走边框和开刻。",
    };
  }
  if (!canActOnWorkflow) return null;
  if (!hostReady) {
    return { id: "draw-target-notice", tone: "warn", text: `${drawTargetMissingText(form)}后再开刻` };
  }
  if (!summaryAllowsSend) {
    return { id: "draw-send-blocked", tone: "warn", text: "这种材料和厚度还没有可用的参数，暂时不能开刻。请换材料，或到“怎么刻”里自己填功率和速度。" };
  }
  return null;
}

/** 预览与任务：先看效果，再对准起点、移头、对位；刻的时候进度和停止排在最前面，刀路文件放最后。 */
export function DrawSendCard({
  form,
  busy,
  framingBusy = false,
  workflowId,
  result,
  web,
  jobSummary,
  previewStale,
  hostReady,
  canActOnWorkflow,
  summaryAllowsSend,
  framingShape,
  setFramingShape,
  framingShapeReadOnly = false,
  motionPayload,
  workArea = null,
  setStatus,
  resumeWorkflow,
  runFraming,
  cancelWorkflow,
  adoptRegistered,
  adoptFeedbackWorkflow,
  downloadFromUrl,
  jobStatusUnknown = false,
  activeJobs = [],
  framingNote = "",
  previewNote = "",
  connectionStatus = null,
  dryRunEnabled = undefined,
  connectionView = null,
  onOpenConnection = null,
}) {
  const status = result?.result?.status;
  const jobActive = isDrawJobActive({ result, workflowId, jobStatusUnknown, activeJobs });
  const activeJobEntry =
    workflowId && Array.isArray(activeJobs)
      ? activeJobs.find((job) => (job?.workflowId || job?.workflow_id || job?.jobId || job?.job_id) === workflowId)
      : null;
  const jobUnknown = Boolean(
    status === "unknown"
    || (jobStatusUnknown && workflowId)
    || activeJobEntry?.stateUnknown === true
    || activeJobEntry?.state === "unknown",
  );
  const sendProgress = sendProgressFromResult(result?.result?.send_result);
  const isDrawStreamingStatus = status === "running" || status === "sending";
  const liveOverrideTarget = isDrawStreamingStatus
    ? resolveLiveOverrideTarget({
        sendProgress,
        activeJobs,
        currentWorkflow: workflowId ? { workflow_id: workflowId } : null,
        requireWorkflowMatch: true,
      })
    : null;
  const canLiveOverride =
    isDrawStreamingStatus
    && !jobUnknown
    && sendProgress?.mode !== "sd_offline"
    && Boolean(liveOverrideTarget);
  const externalBusy = isExternalMachineBusy(connectionStatus, jobActive || framingBusy);
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
  const canResume = Boolean(
    canActOnWorkflow
      && !previewStale
      && hostReady
      && !jobActive
      && !externalBusy
      && canResumeJob(sendProgress, status, dryRunEnabled),
  );
  const dryRunResumeBlocked = getDryRunResumeBlockedMessage(sendProgress, status, dryRunEnabled);
  const notice = drawSendNotice({ canActOnWorkflow, previewStale, hostReady, summaryAllowsSend, form, externalReason });
  const pathUrl = web.gcode_preview_url || web.image_preview_url;
  const source = result?.result?.artifacts?.path_preview_file || pathUrl;

  const record = result?.result;
  const origin = drawOriginKind(record, form.origin);
  const showProgress = Boolean(
    jobActive || (sendProgress && sendProgress.total > 0 && status && status !== "pending"),
  );
  const progressPct = sendProgress && sendProgress.total > 0
    ? Math.max(0, Math.min(100, Math.round((sendProgress.sent / sendProgress.total) * 100)))
    : 0;
  const hull = record?.artifacts?.frame_hull_mm;
  const layered = record?.artifacts?.mode === "layers";
  const total = sendProgress?.total || 0;
  const log = (_tag, text) => setStatus?.(text);
  return (
    <div className="m-draw-send" id="draw-send-pane">
      {notice ? <Warn id={notice.id}>{notice.text}</Warn> : null}
      {dryRunResumeBlocked ? <Warn id="draw-dry-run-resume-notice">{dryRunResumeBlocked}</Warn> : null}

      {showProgress || canResume ? (
        <Group>
          {showProgress ? (
            <CardBlock id="draw-send-progress" role={jobUnknown ? "alert" : "status"}>
              <div className="m-draw-progress-head">
                <b>{jobUnknown ? "状态未知，请到设备旁确认" : jobActive ? "正在刻" : status === "completed" ? "刻完了" : "上次停在这里"}</b>
                <span className="m-num">{total > 0 ? `${progressPct}%（${sendProgress.sent} / ${total} 行）` : jobUnknown ? "进度未知" : "正在准备…"}</span>
              </div>
              <ProgressBar label="雕刻进度" value={progressPct} indeterminate={jobActive && !jobUnknown && total === 0} />
            </CardBlock>
          ) : null}
          {canLiveOverride ? <DrawLiveOverride target={liveOverrideTarget} onLog={log} /> : null}
          {(canResume && resumeWorkflow) || jobActive ? <CardBlock className="m-draw-actions-row">
            {canResume && resumeWorkflow ? (
              <Button id="draw-resume-send-btn" variant="pri" onClick={resumeWorkflow} disabled={busy}>{formatResumeActionLabel(sendProgress)}</Button>
            ) : null}
            {jobActive && canActOnWorkflow ? (
              <Button id="draw-cancel-job-btn" variant="danger" onClick={cancelWorkflow} disabled={busy}
                title="停下来，不再往下刻；紧急情况请按右上角急停">取消任务</Button>
            ) : null}
          </CardBlock> : null}
        </Group>
      ) : null}

      {!previewStale && source ? <DrawBurn source={source} material={form.material} />
        : <p className="m-gnote" id="draw-preview-empty">{previewStale ? "预览更新后，这里显示新的效果。" : "画好图案后，这里显示刻出来的样子。"}</p>}
      {previewNote ? <Warn tone="info" id="draw-preview-note">{previewNote}</Warn> : null}

      {canActOnWorkflow ? (
        <Group>
          <Row id="draw-origin-note" leading={<OriginBadge origin={origin} />} title={`激光头对准${ORIGIN_LABELS[origin]}`}
            subtitle={record?.registration ? drawOriginNote(record, form.origin) : "走边框和正式刻都从这里开始"}
            trailing={<Button size="sm" id="draw-framing-btn" onClick={runFraming} title={externalReason || undefined}
              disabled={busy || jobActive || externalBusy || previewStale || !hostReady || !jobSummary?.actual_width_mm}>走边框</Button>} />
          {Array.isArray(hull) && hull.length >= 3 ? (
            <Row title="走边框时贴着图案走" subtitle={framingShapeReadOnly ? "手机上只能看，请在电脑上改" : null} trailing={
              <Switch id="draw-framing-hull" label="走边框时贴着图案走" checked={framingShape === "hull"} disabled={framingShapeReadOnly}
                onChange={(on) => setFramingShape(on ? "hull" : "box")} />
            } />
          ) : null}
          {framingNote ? <CardBlock id="draw-send-status" role="status">{framingNote}</CardBlock> : null}
        </Group>
      ) : null}

      <DrawAlign connectionForm={form} connectionStatus={connectionStatus} busy={busy} framingBusy={framingBusy}
        jobActive={jobActive} activeJobs={activeJobs} onLog={setStatus} registration={canActOnWorkflow ? {
          workflow: record,
          connectionForm: form,
          connectionStatus,
          machineMotion: motionPayload.machine_motion,
          workArea,
          disabled: busy || previewStale || jobActive || externalBusy,
          onLog: log,
          onRegistered: adoptRegistered,
          sessionKey: REGISTRATION_DRAW_SESSION_KEY,
        } : null} />

      <Group>
        {canActOnWorkflow ? <DrawFeedback workflowId={workflowId} origin={record?.feedback_origin}
          disabled={busy || previewStale || jobActive} onAdopt={adoptFeedbackWorkflow} /> : null}
        {connectionView ? <Row id="draw-send-connection" title="雕刻机" subtitle={`${connectionView.modeLabel} · ${connectionView.targetText}`}
          value={connectionView.statusText} chevron onClick={onOpenConnection} /> : null}
        {pathUrl ? <Disclosure id="draw-raw-path" title={`查看原始刀路${previewStale ? "（上一版）" : ""}`} defaultOpen={layered}>
          <PreviewImage url={pathUrl} stale={previewStale} tone="dark" invert={result?.result?.artifacts?.mode === "raster"} layered={layered} />
        </Disclosure> : null}
        {canActOnWorkflow && web.gcode_download_url ? <Row id="draw-download-gcode-btn" leading={<Download size={18} aria-hidden="true" />}
          title="导出 G 码文件" onClick={() => downloadFromUrl(web.gcode_download_url, "laser-job.gcode", "G 码文件")} /> : null}
      </Group>
    </div>
  );
}

/** 弹层底栏的两个按钮。开刻条件与画板底栏一致，不能刻时按钮写明在等什么。 */
export function DrawSendFooter({
  result, workflowId, jobStatusUnknown, activeJobs, busy, framingBusy, connectionStatus, excalidrawAPI,
  previewStale, canConfirmSend, generatePreview, openSendConfirmation,
}) {
  const jobActive = isDrawJobActive({ result, workflowId, jobStatusUnknown, activeJobs });
  const externalBusy = isExternalMachineBusy(connectionStatus, jobActive || framingBusy);
  return <>
    <Button id="draw-dock-preview-btn" onClick={() => generatePreview()} disabled={busy || jobActive || !excalidrawAPI}>
      {busy ? "请稍等…" : workflowId ? "重新生成预览" : "生成预览"}
    </Button>
    <Button id="draw-confirm-send-btn" variant="pri" onClick={openSendConfirmation}
      disabled={busy || jobActive || externalBusy || !canConfirmSend} title={externalBusy ? externalMachineBusyReason(connectionStatus) : undefined}>
      {jobActive ? "正在雕刻…" : externalBusy ? "机器正在运行" : previewStale ? "预览更新中…" : "开始雕刻"}
    </Button>
  </>;
}
