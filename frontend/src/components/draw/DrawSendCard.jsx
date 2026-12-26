import React from "react";
import { Eye, Flame, Save, Send, Square, UploadCloud } from "lucide-react";
import { drawTargetMissingText } from "../../drawConnection.js";
import {
  canResumeJob,
  formatResumeActionLabel,
  getDryRunResumeBlockedMessage,
  sendProgressFromResult,
} from "../../estopResumeState.js";
import { REGISTRATION_DRAW_SESSION_KEY, drawOriginNote, resolveLiveOverrideTarget } from "../../registrationState.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { FeedbackPanel } from "../FeedbackPanel.jsx";
import { OriginBadge } from "../OriginBadge.jsx";
import RegistrationPanel from "../RegistrationPanel.jsx";
import { WorkbenchHeadJogPanel } from "../workbench/WorkbenchHeadJogPanel.jsx";
import { LiveOverrideBar } from "../workbench/WorkbenchMonitorCard.jsx";
import { JobSummaryCard } from "./JobSummaryCard.jsx";
import { useBurnArt } from "../../materials/useBurnArt.js";
import { materialLook } from "../../materials/materialLook.js";
import { PreviewImage } from "./PreviewImage.jsx";

function DrawBurn({ source, material }) {
  const burn = useBurnArt({ source, material });
  if (!burn.url || burn.source !== source) return burn.failed ? <p>效果图未能加载，请查看原始刀路。</p> : null;
  return <div id="draw-burn" style={{ backgroundImage: `url(${materialLook(material).texture})` }}>
    <img alt="材料上的雕刻效果" src={burn.url} style={{ mixBlendMode: burn.blend }} />
  </div>;
}

function openDrawHeadJogPanel() {
  const panel = document.getElementById("draw-head-jog");
  if (!panel) return;
  if (!panel.open) panel.querySelector("summary")?.click();
  panel.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
}
const DRAW_REGISTRATION_JOG = {
  hint: "点动：用上方「现场移头与对刀原点」把激光头（激光关闭）对准标记，再点“记录”",
  openLabel: "打开移头面板",
  onOpen: openDrawHeadJogPanel,
};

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
      text: "预览已过期，下面是上一版刀路。更新后才能走边框或发送。",
    };
  }
  if (!canActOnWorkflow) return null;
  if (!hostReady) {
    return { id: "draw-target-notice", tone: "warn", text: `${drawTargetMissingText(form)}后再发送` };
  }
  if (!summaryAllowsSend) {
    return { id: "draw-send-blocked", tone: "warn", text: "当前不可发送：请检查精确厚度参数与服务端确认权限" };
  }
  return null;
}

/**
 * 创意画板 ③ 预览与发送卡（r49 重新布局，2026-11-17 用户要求）：
 * ① 主操作“生成预览 / 确认发送”并排；② 只显示一条最该看的提示与开刻前激光头位置；
 * ③ 深色底刀路预览（与画板一致）；④ 作业摘要；⑤ 有任务时一行次要操作：先走边框、沿外轮廓、下载 G-code、取消任务；
 * ⑥ 两点对位与刻完反馈默认收起。
 */
export function DrawSendCard({
  form,
  busy,
  framingBusy = false,
  excalidrawAPI,
  workflowId,
  result,
  web,
  jobSummary,
  previewStale,
  hostReady,
  canActOnWorkflow,
  canConfirmSend,
  summaryAllowsSend,
  framingShape,
  setFramingShape,
  framingShapeReadOnly = false,
  motionPayload,
  workArea = null,
  setStatus,
  generatePreview,
  openSendConfirmation,
  resumeWorkflow,
  runFraming,
  cancelWorkflow,
  adoptRegistered,
  adoptFeedbackWorkflow,
  downloadFromUrl,
  jobStatusUnknown = false,
  activeJobs = [],
  framingNote = "",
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

  const origin = result?.result?.registration ? "point2" : result?.result?.artifacts?.origin || form.origin;
  const showProgress = Boolean(
    jobActive || (sendProgress && sendProgress.total > 0 && status && status !== "pending"),
  );
  const progressPct = sendProgress && sendProgress.total > 0
    ? Math.max(0, Math.min(100, Math.round((sendProgress.sent / sendProgress.total) * 100)))
    : 0;
  return (
    <div className="draw-send-card" data-wb-card="draw-send" id="draw-send-pane">
      <div className="wb-card-body draw-send-scroll">
        {!previewStale && source && <DrawBurn source={source} material={form.material} />}
        <div className="draw-preview-stage">
          <details open={result?.result?.artifacts?.mode === "layers" || !source}><summary>查看原始刀路{previewStale ? "（上一版）" : ""}</summary>
          <PreviewImage
            url={pathUrl}
            stale={previewStale}
            tone="dark"
            invert={result?.result?.artifacts?.mode === "raster"}
            layered={result?.result?.artifacts?.mode === "layers"}
            empty="生成预览后在这里看实际要刻的刀路"
          />
          </details>
          {canActOnWorkflow && web.gcode_download_url ? (
            <button
              type="button"
              id="draw-download-gcode-btn"
              className="btn btn-ghost draw-preview-gcode-btn"
              onClick={() => downloadFromUrl(web.gcode_download_url, "laser-job.gcode", "G-code ")}
              title="下载当前生成的 G-code 文件"
            >
              <Save size={12} aria-hidden="true" />
              <span>G-code</span>
            </button>
          ) : null}
        </div>

        {/* 手机底栏放不下连接与起点，收到这里；电脑上底栏已有，样式里隐藏 */}
        {connectionView ? (
          <div className="draw-send-setup">
            <button type="button" id="draw-send-connection" className="btn btn-ghost" onClick={onOpenConnection}>
              <span className={`conn-summary-dot is-${connectionView.statusTone}`} aria-hidden="true" />
              <span>{connectionView.modeLabel} · {connectionView.targetText} · {connectionView.statusText}</span>
              <b>修改</b>
            </button>
            {canActOnWorkflow && !previewStale ? null : (
              <span className="wb-origin-inline">
                <OriginBadge origin={form.origin} />
                <span>对刀起点：{form.origin === "center" ? "正中间" : "左下角"}</span>
              </span>
            )}
          </div>
        ) : null}

        {/* 统一状态 / 告警 / 实时进度与倍率槽 */}
        {notice ? (
          <div className={`draw-send-notice is-${notice.tone}`} id={notice.id} role="status">
            {notice.text}
          </div>
        ) : null}
        {dryRunResumeBlocked ? (
          <div className="draw-send-notice is-warn" id="draw-dry-run-resume-notice" role="status">
            {dryRunResumeBlocked}
          </div>
        ) : null}
        {canActOnWorkflow && !previewStale ? (
          <div className="draw-send-origin wb-origin-inline" id="draw-origin-note">
            <OriginBadge origin={origin} />
            <span>{drawOriginNote(result?.result, form.origin)}</span>
          </div>
        ) : null}
        {framingNote ? (
          <div className="draw-send-status" id="draw-send-status" role="status">
            {framingNote}
          </div>
        ) : null}
        {showProgress ? (
          <div className="draw-send-progress" id="draw-send-progress" role={jobUnknown ? "alert" : "status"}>
            <div className="draw-send-progress-head">
              <span>
                {jobUnknown
                  ? "状态未知，请到设备旁确认"
                  : jobActive
                    ? "正在流式下发刀路"
                    : status === "completed"
                      ? "本次下发已完成"
                      : "下发进度记录"}
              </span>
              <span className="mono">
                {sendProgress && sendProgress.total > 0
                  ? `${progressPct}% · ${sendProgress.sent} / ${sendProgress.total} 行`
                  : jobUnknown
                    ? "进度未知"
                    : "连接与准备中…"}
              </span>
            </div>
            <div className="draw-send-progress-track">
              <div
                className={`draw-send-progress-fill${jobActive && !jobUnknown && (!sendProgress || sendProgress.total === 0) ? " is-indeterminate" : ""}`}
                style={{ width: sendProgress && sendProgress.total > 0 ? `${progressPct}%` : "35%" }}
              />
            </div>
          </div>
        ) : null}
        {canLiveOverride ? (
          <LiveOverrideBar
            idPrefix="draw"
            target={liveOverrideTarget}
            onLog={(_tag, text) => setStatus?.(text)}
          />
        ) : null}

        <JobSummaryCard summary={jobSummary} compact />

        {canActOnWorkflow ? (
          <div className="draw-send-secondary" role="toolbar" aria-label="预览后的操作">
            <button
              type="button"
              id="draw-framing-btn"
              className="btn btn-ghost wb-sec-btn"
              onClick={runFraming}
              disabled={busy || jobActive || externalBusy || previewStale || !hostReady || !jobSummary?.actual_width_mm}
              title={externalBusy ? externalReason : "从激光头当前位置沿作品外框绕一圈对位，不出光"}
            >
              <Eye size={14} aria-hidden="true" />
              <span>先走边框</span>
            </button>
            {Array.isArray(result?.result?.artifacts?.frame_hull_mm) && result.result.artifacts.frame_hull_mm.length >= 3 ? (
              <label
                className="checkbox-row wb-framing-shape"
                title={
                  framingShapeReadOnly
                    ? "手机 / 局域网只读，请在电脑主窗口修改走边框方式"
                    : "沿图形外轮廓（橡皮筋）走，而不是外接矩形"
                }
              >
                <input
                  type="checkbox"
                  id="draw-framing-hull"
                  checked={framingShape === "hull"}
                  disabled={framingShapeReadOnly}
                  onChange={(event) => {
                    if (framingShapeReadOnly) return;
                    const next = event.target.checked ? "hull" : "box";
                    setFramingShape(next);
                  }}
                />
                <span>沿外轮廓</span>
              </label>
            ) : null}
            {canResume && resumeWorkflow ? (
              <button
                type="button"
                id="draw-resume-send-btn"
                className="btn btn-hud-fire btn-resume wb-sec-btn"
                onClick={resumeWorkflow}
                disabled={busy}
                title="从上次安全停机记录的断点行继续流式下发剩余 G-code"
              >
                <Flame size={14} aria-hidden="true" />
                <span>{formatResumeActionLabel(sendProgress)}</span>
              </button>
            ) : null}
            {jobActive ? (
              <button
                type="button"
                id="draw-cancel-job-btn"
                className="btn btn-ghost wb-sec-btn is-warn"
                onClick={cancelWorkflow}
                disabled={busy}
                title="停止后续发送并请求安全停机；紧急情况请按顶栏急停"
              >
                <Square size={14} aria-hidden="true" />
                <span>取消任务</span>
              </button>
            ) : null}
          </div>
        ) : null}

        {/* 3 项低频进阶区默认折叠，保持任务面板主次清晰 */}
        <WorkbenchHeadJogPanel
          idPrefix="draw"
          foldId="draw-head-jog"
          connectionForm={form}
          connectionStatus={connectionStatus}
          busy={busy}
          framingBusy={framingBusy}
          overlayStatus={jobActive ? "running" : "pending"}
          activeJobs={activeJobs}
          onLog={(_tag, text) => setStatus?.(text)}
        />
        {canActOnWorkflow ? (
          <RegistrationPanel
            workflow={result?.result}
            connectionForm={form}
            connectionStatus={connectionStatus}
            machineMotion={motionPayload.machine_motion}
            workArea={workArea}
            disabled={busy || previewStale || jobActive || externalBusy}
            onLog={(_tag, text) => setStatus(text)}
            onRegistered={adoptRegistered}
            idPrefix="draw-reg"
            rootId="draw-registration"
            sessionKey={REGISTRATION_DRAW_SESSION_KEY}
            externalJog={DRAW_REGISTRATION_JOG}
          />
        ) : null}
        {canActOnWorkflow ? (
          <details className="fill-options draw-feedback-fold" id="draw-feedback-fold">
            <summary>
              <span className="fill-options-title">刻完反馈与调参</span>
              <span className="fill-options-summary">刻太浅 / 过焦 / 没切透</span>
            </summary>
            <div className="draw-feedback-fold-body">
              <FeedbackPanel
                workflowId={workflowId}
                origin={result?.result?.feedback_origin}
                showHeading={false}
                disabled={busy || previewStale || jobActive}
                onAdopt={adoptFeedbackWorkflow}
              />
            </div>
          </details>
        ) : null}
      </div>

      <div className="draw-send-primary draw-send-footer">
        <button type="button" id="draw-dock-preview-btn" className="m-btn m-btn-sec" onClick={() => generatePreview()} disabled={busy || jobActive || !excalidrawAPI}>
          <UploadCloud size={16} />
          {busy ? "正在解算..." : workflowId ? "重新生成预览" : "生成预览"}
        </button>
        <button
          type="button"
          id="draw-confirm-send-btn"
          className="m-btn m-btn-pri"
          onClick={openSendConfirmation}
          disabled={busy || jobActive || externalBusy || !canConfirmSend}
          title={externalBusy ? externalReason : undefined}
        >
          <Send size={16} />
          {externalBusy ? "激光机运行中" : previewStale ? "参数已改 · 请先重算" : "确认发送"}
        </button>
      </div>
    </div>
  );
}
