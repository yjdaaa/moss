import React from "react";
import { ShieldAlert, X } from "lucide-react";
import { Button, Check, Disclosure, IconButton, LinkButton, ProgressBar, Sheet } from "../ui/index.js";
import { RequestDetails } from "../features/run/RequestDetails.jsx";
import { requestVoiceGoto } from "../features/voice/voiceRoutes.js";
import {
  agentApprovalPreview,
  approvalCheckText,
  approvalTagText,
  canApprove,
  kindLabel,
  shortDigest,
  sourceLabel,
  targetText,
} from "../shared/job/approvalState.js";
import { jobSafetyNotice } from "../shared/job/approvalJobMonitor.js";
import { SendOverlay } from "./SendOverlay.jsx";
import { useTrackedJob } from "../jobs/useTrackedJob.js";
import { startApprovalCenterPolling, useApprovalQueue } from "../approvals/useApprovalQueue.js";

export { startApprovalCenterPolling };

const SOURCE_SHORT = { mcp_bridge: "小智", lan: "局域网设备", gateway: "小智", voice: "小智" };

function plainRiskHint(kind) {
  if (kind === "external_tool") return "将调用第三方外部工具，请先核对参数与数据范围";
  if (kind === "agent_run") return "将在本机工作目录里运行 Agent，可能修改文件并产生费用";
  if (kind === "home_control") return "将控制家居设备，请在家居审批里核对参数后批准";
  if (kind === "framing") return "激光头将沿边框移动，请确认机器周围无障碍";
  if (kind === "safe_action") return "将驱动激光机执行设备动作，请确认机器旁安全";
  return "将驱动激光头运动并出光，请先核对参数与现场安全";
}

/**
 * 全局审批卡（技术书 §9.5.2，实施清单 P1-09）：挂在 App 根组件，任何页面都会弹出。
 * 队列逻辑在 approvals/useApprovalQueue.js，发送跟踪在 jobs/useTrackedJob.js。
 */
export function ApprovalCenter({
  open,
  run,
  onOpenChange,
  onPendingCountChange,
  onPendingTargetsChange = null,
  pendingApprovalSig = null,
  dryRunStatus = null,
}) {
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
  if (!enabled) return null;

  const isWorkflow = shown?.kind === "workflow_confirm_send";
  // n67：独立安全窗口已取消，改为跳到语音中心“隐私与家居 → 家居 → 家居审批”
  const openPrivateApproval = () => {
    requestVoiceGoto({ group: "home-approvals" });
    onOpenChange?.(false);
  };

  const job = trackedJob.job;
  const source = SOURCE_SHORT[shown?.source] || "远程";
  const agent = shown?.kind === "agent_run" && shown.agent ? agentApprovalPreview(shown.agent) : null;
  return (
    <>
      {approvalOpen && (
        <Sheet open id="approval-card" layer="approval" size="md" className="m-request m-request-action" preserveInputFocus
          title={<span id="approval-title">{source}{isWorkflow ? "想开始雕刻" : `请求${kindLabel(shown.kind)}`}</span>}
          onClose={dismissApproval} canClose={!busy}
          headerLeft={failure ? null : <LinkButton id="approval-later" onClick={handleLater} disabled={busy}>稍后处理</LinkButton>}
          headerRight={failure ? (
            <IconButton shape="square" size="sm" id="approval-dismiss" label="关闭" disabled={busy}
              onClick={dismissApproval}><X /></IconButton>
          ) : null}
          footer={failure ? (
            <div className="m-request-footer-actions">
              <Button id="approval-close" onClick={() => removeShown(shown.approval_id)}>关闭</Button>
            </div>
          ) : <>
            {!privateOnly && (
              <div className="m-request-footer-checks">
                <Check id="approval-site-check" checked={checked} disabled={Boolean(failure) || busy}
                  onChange={setChecked} label={approvalCheckText(shown.kind)} />
              </div>
            )}
            <div className="m-request-footer-actions">
              <Button id="approval-reject" onClick={handleReject} disabled={busy}>拒绝</Button>
              {privateOnly ? (
                <Button variant="pri" id="approval-open-private" onClick={openPrivateApproval} disabled={busy}>去家居审批</Button>
              ) : (
                <Button variant="pri" id="approval-approve" onClick={handleApprove}
                  disabled={!canApprove({ checked, busy, failed: Boolean(failure), remaining })}
                  title={remaining <= 0 ? "该审批请求已过期" : !checked ? "请先勾选上方现场安全确认" : undefined}>
                  {busy ? "正在处理…" : shown.kind === "external_tool" ? "批准本次调用" : isWorkflow ? "同意并开刻" : "批准并开始"}
                </Button>
              )}
            </div>
          </>}>
          {dryRunNotice && <div className="m-run-dry" id="approval-dry-run-notice" role="status">{dryRunNotice}</div>}
          {pending.length > 1 && <p>还有 {pending.length - 1} 个请求等待处理</p>}
          <div className="m-request-intro"><ShieldAlert />{plainRiskHint(shown.kind)}</div>
          <RequestDetails prefix="approval" workflow={isWorkflow} details={details} previewUrl={previewUrl}
            summary={shown.summary} target={targetText(shown.target)}>
            {shown.summary && details?.content && details.content !== shown.summary ? (
              <>
                <dt>请求说明</dt>
                <dd>{shown.summary}</dd>
              </>
            ) : null}
          </RequestDetails>
          {shown.kind === "external_tool" && (
            <div className="m-request-note">
              <b>参数预览（敏感字段已隐藏，长内容可能截断）</b>
              <pre>{JSON.stringify(shown.external?.arguments ?? {}, null, 2)}</pre>
              这是第三方操作，MOSS 无法保证该服务的安全性。不确定时请选择拒绝。
            </div>
          )}
          {agent && (
            <div className="m-request-note" id="approval-agent-preview">
              <b>Agent 任务预览 · {agent.providerLabel} · 工作目录：{agent.workspaceLabel}</b>
              <pre>{agent.task}</pre>{agent.warning}
            </div>
          )}
          {approvalWarnings.length > 0 && (
            <div className="m-request-note" id="approval-risk-warnings" role="note">风险提示：{approvalWarnings.join("；")}</div>
          )}
          {!failure && (
            <div className="m-request-timer" aria-live="polite">
              <span className="m-num">{remaining} s</span>
              <ProgressBar value={percent} label="请求剩余时间" />过期后需重新发起
            </div>
          )}
          {privateOnly && (
            <div className="m-request-note" id="approval-private-hint">家居控制要在「设备 → 小智 → 音乐、资料、联网、家居 → 控制家里的设备」里核对参数后批准。批准后会实际操作设备。不确定时请拒绝。</div>
          )}
          <div className="m-request-more">
            <Disclosure title="详细" id="approval-more-details" summary={sourceLabel(shown.source, shown.session_id)} keepMounted>
              <dl className="m-request-more-kv">
                {details?.powerRaw && !details?.layers?.length && (
                  <>
                    <dt>原始功率</dt>
                    <dd className="m-mono">{details.powerRaw}</dd>
                  </>
                )}
                <dt>风险级别</dt>
                <dd>{approvalTagText(shown.kind)}</dd>
                <dt>来源</dt>
                <dd>{sourceLabel(shown.source, shown.session_id)}</dd>
                <dt>校验摘要</dt>
                <dd className="m-mono" title={shown.digest}>sha256 {shortDigest(shown.digest)}</dd>
              </dl>
            </Disclosure>
          </div>
          {failure && <div className="m-run-warning" role="alert" id="approval-error">{failure.text}</div>}
        </Sheet>
      )}
      <SendOverlay run={run} taskId={job?.id} target={job?.target} dryRunStatus={dryRunStatus}
        visible={Boolean(job)}
        status={job?.status}
        progress={job?.progress}
        safetyNotice={jobSafetyNotice(job)}
        unknown={job?.connectionLost || job?.awaitingLaunch}
        keepEmergencyStop={Boolean(job)}
        cancelLabel={job?.kind === "workflow" ? "取消后续发送" : "停止"}
        onCancel={trackedJob.cancel}
        onEmergencyStop={trackedJob.emergencyStop}
        onClose={trackedJob.clear}
      />
    </>
  );
}
