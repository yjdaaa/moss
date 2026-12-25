import React, { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { ShieldAlert, X } from "lucide-react";
import { HOME_APPROVALS, requestVoiceFocus } from "../voiceFocus.js";
import { isTopmostModalBackdrop } from "./AppDialog.jsx";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import {
  agentApprovalPreview,
  approvalCheckText,
  approvalTagText,
  canApprove,
  kindLabel,
  shortDigest,
  sourceLabel,
  targetText,
} from "../approvalState.js";
import { jobSafetyNotice } from "../approvalJobMonitor.js";
import { SendOverlay } from "./SendOverlay.jsx";
import { useTrackedJob } from "../jobs/useTrackedJob.js";
import { startApprovalCenterPolling, useApprovalQueue } from "../approvals/useApprovalQueue.js";

export { startApprovalCenterPolling };

const SOURCE_SHORT = { mcp_bridge: "小智", lan: "局域网设备", gateway: "小智", voice: "小智" };

/**
 * 全局审批卡（技术书 §9.5.2，实施清单 P1-09）：挂在 App 根组件，任何页面都会弹出。
 * 队列逻辑在 approvals/useApprovalQueue.js，发送跟踪在 jobs/useTrackedJob.js。
 */
export function ApprovalCenter({
  open,
  onOpenChange,
  onPendingCountChange,
  onPendingTargetsChange = null,
  pendingApprovalSig = null,
  dryRunStatus = null,
}) {
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);

  const trackedJob = useTrackedJob();
  const queue = useApprovalQueue({
    open,
    onOpenChange,
    onPendingCountChange,
    onPendingTargetsChange,
    pendingApprovalSig,
    dryRunStatus,
    hasActiveJobRef: trackedJob.jobRef,
    onStartJob: trackedJob.start,
  });

  const {
    enabled,
    pending,
    shown,
    details,
    previewUrl,
    remaining,
    percent,
    checked,
    setChecked,
    busy,
    failure,
    warnings: approvalWarnings,
    privateOnly,
    dryRunNotice,
    approve: handleApprove,
    reject: handleReject,
    later: handleLater,
    dismiss: dismissApproval,
    removeShown,
  } = queue;

  const approvalOpen = enabled && Boolean(open && shown);
  useModalFocusTrap({ backdropRef, dialogRef, enabled: approvalOpen, preserveInputFocus: true });

  useEffect(() => {
    if (!approvalOpen) return undefined;
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        dismissApproval();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [approvalOpen, dismissApproval]);

  if (!enabled) return null;

  const isWorkflow = shown?.kind === "workflow_confirm_send";
  // n67：独立安全窗口已取消，改为跳到语音中心“隐私与家居 → 家居 → 家居审批”
  const openPrivateApproval = () => {
    requestVoiceFocus(HOME_APPROVALS);
    if (window.location.pathname !== "/voice") {
      window.history.pushState({}, "", "/voice");
      window.dispatchEvent(new PopStateEvent("popstate"));
    }
    onOpenChange?.(false);
  };

  const content = approvalOpen ? (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop approval-backdrop approval-center-box approval-center-modal"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !busy) {
          dismissApproval();
        }
        backdropPressRef.current = false;
      }}
    >
      <div ref={dialogRef} className="mat-modal approval-card" role="dialog" aria-modal="true" aria-labelledby="approval-title" id="approval-card">
        <div className="mat-modal-head">
          <h3 id="approval-title" className="approval-title">
            <ShieldAlert size={18} aria-hidden="true" />
            <span>{SOURCE_SHORT[shown.source] || "远程"}请求{kindLabel(shown.kind)}</span>
          </h3>
          <div className="approval-head-actions">
            <span className="approval-tag">{approvalTagText(shown.kind)}</span>
            <button
              type="button"
              className="mat-modal-close"
              id="approval-dismiss"
              onClick={dismissApproval}
              disabled={busy}
              title={failure ? "关闭" : "稍后处理"}
              aria-label={failure ? "关闭" : "稍后处理"}
            >
              <X size={16} />
            </button>
          </div>
        </div>
        <div className="mat-modal-body">
          {dryRunNotice && (
            <div className="wb-stale-notice" id="approval-dry-run-notice" role="status">
              {dryRunNotice}
            </div>
          )}
          {pending.length > 1 && (
            <div className="approval-queue">还有 {pending.length - 1} 个请求等待处理</div>
          )}
          <div className="approval-grid">
            <div className={`approval-preview${details?.previewInvert ? " is-invert" : ""}`} aria-label="刀路预览">
              {previewUrl ? (
                <img src={previewUrl} alt="刀路预览" />
              ) : (
                <span>{isWorkflow ? (details ? "无预览图" : "正在读取…") : kindLabel(shown.kind)}</span>
              )}
            </div>
            <dl className="approval-kv">
              <dt>内容</dt>
              <dd>{details?.content || shown.summary}</dd>
              {isWorkflow && (
                <>
                  <dt>材料</dt>
                  <dd>{details?.material || "—"}</dd>
                  <dt>参数</dt>
                  <dd>
                    {details?.layers?.length > 0 ? (
                      <div className="layer-summary-list is-compact" id="approval-layers">
                        {details.layers.map((row) => (
                          <div
                            key={`${row.index}-${row.kind}`}
                            className={`layer-summary-row${row.isCut ? " is-cut" : ""}`}
                            data-layer-kind={row.kind}
                          >
                            <div className="layer-summary-head">
                              <span className="layer-summary-order mono">{row.index}.</span>
                              <strong className="layer-summary-name">{row.label}</strong>
                              {row.isCut ? <span className="layer-summary-cut-badge">切穿</span> : null}
                              <span className="layer-summary-craft">{row.craftLabel}</span>
                            </div>
                            <div className="layer-summary-params mono">{row.paramsText}</div>
                          </div>
                        ))}
                      </div>
                    ) : (
                      <>
                        <span className="mono">
                          {[details?.power && `功率 ${details.power}`, details?.feed, details?.passes].filter(Boolean).join(" · ") || "—"}
                        </span>
                        {typeof details?.powerPercent === "number" && (
                          <span className="approval-ruler" aria-label={`功率 ${Math.round(details.powerPercent)}%`}>
                            <i style={{ width: `${details.powerPercent}%` }} />
                          </span>
                        )}
                      </>
                    )}
                  </dd>
                  <dt>尺寸 / 时长</dt>
                  <dd>{[details?.size, details?.duration].filter(Boolean).join(" · ") || "—"}</dd>
                </>
              )}
              <dt>目标设备</dt>
              <dd>{targetText(shown.target)}</dd>
              <dt>来源</dt>
              <dd>{sourceLabel(shown.source, shown.session_id)}</dd>
              <dt>摘要</dt>
              <dd className="mono" title={shown.digest}>sha256 {shortDigest(shown.digest)}</dd>
            </dl>
          </div>
          {shown.kind === "external_tool" && (
            <div className="voice-hint">
              <b>参数预览（敏感字段已隐藏，长内容可能截断）</b>
              <pre className="approval-center-code">{JSON.stringify(shown.external?.arguments ?? {}, null, 2)}</pre>
              <span>这是第三方操作，不代表 MOSS 验证过该服务的安全性。不确定时请选择拒绝。</span>
            </div>
          )}
          {shown.kind === "agent_run" && shown.agent && (() => {
            const agentPreview = agentApprovalPreview(shown.agent);
            return agentPreview ? (
              <div className="voice-hint" id="approval-agent-preview">
                <b>{`Agent 任务预览 · ${agentPreview.providerLabel} · 工作目录：${agentPreview.workspaceLabel}`}</b>
                <pre className="approval-center-code">{agentPreview.task}</pre>
                <span>{agentPreview.warning}</span>
              </div>
            ) : null;
          })()}
          {shown.summary && details?.content && details.content !== shown.summary ? (
            <p className="approval-summary">{shown.summary}</p>
          ) : null}
          {approvalWarnings.length > 0 && (
            <div className="voice-hint" id="approval-risk-warnings" role="note">
              {`⚠️ 风险提示：${approvalWarnings.join("；")}`}
            </div>
          )}
          {!failure && (
            <div className="approval-timer" aria-live="polite">
              <span className="mono">{remaining} s</span>
              <div className="approval-bar"><i style={{ width: `${percent}%` }} /></div>
              <span>过期后需重新发起</span>
            </div>
          )}
          {privateOnly ? (
            <div className="voice-hint" id="approval-private-hint">家居控制要在“语音中心 → 隐私与家居 → 家居审批”里核对参数后批准；批准后会实际操作设备。不确定时请拒绝。</div>
          ) : (
            <label className="approval-check">
              <input
                type="checkbox"
                id="approval-site-check"
                checked={checked}
                disabled={Boolean(failure) || busy}
                onChange={(event) => setChecked(event.target.checked)}
              />
              <span>{approvalCheckText(shown.kind)}</span>
            </label>
          )}
          {failure && (
            <div className="approval-error" role="alert" id="approval-error">{failure.text}</div>
          )}
        </div>
        <div className="mat-modal-foot">
          {failure ? (
            <button type="button" className="btn btn-ghost" id="approval-close" onClick={() => removeShown(shown.approval_id)}>
              关闭
            </button>
          ) : (
            <>
              <button type="button" className="btn btn-ghost" id="approval-later" onClick={handleLater} disabled={busy}>
                稍后处理
              </button>
              <button type="button" className="btn btn-danger" id="approval-reject" onClick={handleReject} disabled={busy}>
                拒绝
              </button>
              {privateOnly ? (
                <button type="button" className="btn btn-primary" id="approval-open-private" onClick={openPrivateApproval} disabled={busy}>
                  去家居审批
                </button>
              ) : (
                <button
                  type="button"
                  className="btn btn-primary"
                  id="approval-approve"
                  onClick={handleApprove}
                  disabled={!canApprove({ checked, busy, failed: Boolean(failure), remaining })}
                  title={
                    remaining <= 0
                      ? "该审批请求已过期"
                      : !checked
                        ? "请先勾选上方现场安全确认"
                        : undefined
                  }
                >
                  {busy ? "正在处理…" : shown.kind === "external_tool" ? "批准本次调用" : "批准并开始"}
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  ) : null;

  const job = trackedJob.job;
  return (
    <>
      {content
        ? typeof document !== "undefined" && document.body
          ? createPortal(content, document.body)
          : content
        : null}
      <SendOverlay
        visible={Boolean(job)}
        status={job?.status}
        progress={job?.progress}
        badge="桌面审批"
        safetyNotice={jobSafetyNotice(job)}
        keepEmergencyStop={Boolean(job)}
        cancelLabel={job?.kind === "workflow" ? "取消后续发送" : "停止"}
        onCancel={trackedJob.cancel}
        onEmergencyStop={trackedJob.emergencyStop}
        onClose={trackedJob.clear}
      />
    </>
  );
}
