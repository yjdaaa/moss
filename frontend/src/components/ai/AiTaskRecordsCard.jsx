import React, { useCallback, useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import { hasDesktopSession } from "../../shared/api/authSession.js";
import {
  AI_RECORD_SOURCES,
  AI_RECORD_TABS,
  buildAiRecordsView,
  formatAiRecordTime,
} from "../../shared/ai/aiCenterState.js";
import { useVoiceSurfaceVisible } from "../VoiceLayout.jsx";

/**
 * AI 中心 · 「AI 任务记录」（r109 二期）：
 * - 按 AI 来源统一展示最近由 AI 生成的雕刻任务（`POST /api/workflow {action:"recent"}`）
 *   与桌面端审批记录（`GET /v1/approvals?status=all`，仅桌面会话可读）；
 * - 严格只读：批准、急停与开始加工仍在全局审批卡和对应操作页完成，本列表不触发硬件动作。
 */
export function AiTaskRecordsCard() {
  const surfaceVisible = useVoiceSurfaceVisible();
  const desktopAvailable = hasDesktopSession();

  const [tab, setTab] = useState("all");
  const [source, setSource] = useState("all");
  const [loading, setLoading] = useState(false);
  const [loadedOnce, setLoadedOnce] = useState(false);
  const [workflows, setWorkflows] = useState([]);
  const [approvals, setApprovals] = useState([]);
  const [approvalsLimit, setApprovalsLimit] = useState(0);
  const [workflowError, setWorkflowError] = useState("");
  const [approvalsError, setApprovalsError] = useState("");
  const loadSeqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refresh = useCallback(async () => {
    const seq = ++loadSeqRef.current;
    setLoading(true);
    const readDesktop = hasDesktopSession();
    try {
      const [wfRes, aprRes] = await Promise.all([
        postJson("/api/workflow", { action: "recent" }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).catch((err) => ({
          ok: false,
          error: err instanceof Error ? err.message : String(err),
        })),
        readDesktop
          ? getJson("/v1/approvals?status=all", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).catch((err) => ({
              ok: false,
              error: err instanceof Error ? err.message : String(err),
            }))
          : Promise.resolve(null),
      ]);
      if (!mountedRef.current || seq !== loadSeqRef.current) return;

      if (wfRes?.ok && wfRes.data?.success) {
        setWorkflows(Array.isArray(wfRes.data.result?.workflows) ? wfRes.data.result.workflows : []);
        setWorkflowError("");
      } else {
        const msg = typeof wfRes?.data?.result === "string" && wfRes.data.result
          ? wfRes.data.result
          : wfRes?.error || (wfRes?.status ? `HTTP ${wfRes.status}` : "无法读取最近任务");
        setWorkflowError(msg);
      }

      if (readDesktop && aprRes) {
        if (aprRes.ok && aprRes.data?.success) {
          setApprovals(Array.isArray(aprRes.data.result?.approvals) ? aprRes.data.result.approvals : []);
          setApprovalsLimit(Number(aprRes.data.result?.limit) || 0);
          setApprovalsError("");
        } else {
          const msg = typeof aprRes?.data?.result === "string" && aprRes.data.result
            ? aprRes.data.result
            : aprRes?.error || (aprRes?.status ? `HTTP ${aprRes.status}` : "无法读取审批记录");
          setApprovalsError(msg);
        }
      }
      setLoadedOnce(true);
    } finally {
      if (mountedRef.current && seq === loadSeqRef.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    if (!surfaceVisible) return;
    void refresh();
  }, [surfaceVisible, refresh]);

  const visibleSources = desktopAvailable
    ? AI_RECORD_SOURCES
    : AI_RECORD_SOURCES.filter((item) => item.id !== "lan");
  const effectiveSource = visibleSources.some((item) => item.id === source) ? source : "all";
  const effectiveTab = !desktopAvailable && tab === "approvals" ? "all" : tab;

  const view = buildAiRecordsView({
    workflows,
    approvals,
    approvalsLimit,
    approvalsError,
    approvalsAvailable: desktopAvailable,
    tab: effectiveTab,
    source: effectiveSource,
  });

  const activeTabFailed = (effectiveTab === "workflows" && Boolean(workflowError))
    || (effectiveTab === "approvals" && desktopAvailable && Boolean(approvalsError))
    || (effectiveTab === "all" && (Boolean(workflowError) || (desktopAvailable && Boolean(approvalsError))));

  return (
    <div className="voice-block ai-records-card" id="ai-task-records">
      <div className="ai-records-toolbar">
        <div className="ai-records-tabs" role="tablist" aria-label="记录类型筛选">
          {AI_RECORD_TABS.map((item) => {
            if (item.id === "approvals" && !desktopAvailable) return null;
            const count = item.id === "all"
              ? view.counts.all
              : item.id === "workflows"
                ? view.counts.workflows
                : view.counts.approvals;
            const active = effectiveTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                role="tab"
                id={`ai-records-tab-${item.id}`}
                aria-selected={active}
                className={`ob-chip${active ? " on" : ""}`}
                onClick={() => setTab(item.id)}
              >
                <span>{item.label}</span>
                <span className="mono">{count}</span>
              </button>
            );
          })}
        </div>

        <div className="ai-records-controls">
          <select
            id="ai-records-source"
            className="select-input ai-records-source-select"
            value={effectiveSource}
            onChange={(event) => setSource(event.target.value)}
            aria-label="按 AI 来源筛选"
          >
            {visibleSources.map((item) => (
              <option key={item.id} value={item.id}>{item.label}</option>
            ))}
          </select>
          <button
            type="button"
            id="ai-records-refresh"
            className="btn btn-ghost"
            onClick={() => void refresh()}
            disabled={loading}
          >
            <RefreshCw size={13} className={loading ? "spin" : ""} aria-hidden="true" />
            <span>{loading ? "刷新中…" : "刷新"}</span>
          </button>
        </div>
      </div>

      <div className="ai-records-meta" id="ai-records-meta">
        <span>AI 任务：最近 {view.counts.workflows} 条（最多 50 条）</span>
        <span>·</span>
        <span>审批记录：{view.approvalNote}</span>
        {view.counts.pendingApprovals > 0 ? (
          <span className="ob-pill ob-pill--sm ob-pill--warn">
            {view.counts.pendingApprovals} 项待审批（截至上次刷新，请到对应审批处处理）
          </span>
        ) : null}
      </div>

      {workflowError ? (
        <div className="voice-hint voice-hint--bad" role="alert" id="ai-records-wf-error">
          读取 AI 任务失败：{workflowError}
        </div>
      ) : null}
      {desktopAvailable && approvalsError ? (
        <div className="voice-hint voice-hint--bad" role="alert" id="ai-records-apr-error">
          读取审批记录失败：{approvalsError}
        </div>
      ) : null}

      {!loadedOnce && loading ? (
        <div className="ai-records-empty">正在读取最近的 AI 任务与审批记录…</div>
      ) : view.items.length === 0 ? (
        activeTabFailed ? null : (
          <div className="ai-records-empty" id="ai-records-empty">
            {effectiveSource !== "all" || effectiveTab !== "all"
              ? "当前筛选条件下没有记录，可切回「全部来源」查看。"
              : "还没有 AI 生成的任务或审批记录。通过小智或接入点下发任务后会显示在这里。"}
          </div>
        )
      ) : (
        <ul className="ai-records-list" id="ai-records-list">
          {view.items.map((row) => (
            <li key={row.id} className={`ai-record-row is-${row.recordType}`} data-record-type={row.recordType} data-source={row.source}>
              <div className="ai-record-main">
                <div className="ai-record-head">
                  <span className="ai-record-type">{row.typeLabel}</span>
                  <span className="ai-record-source">{row.sourceLabel}</span>
                  <span className={`ob-pill ob-pill--sm ob-pill--${row.status.tone}`}>
                    {row.status.label}
                  </span>
                  <span className="ai-record-time mono">{formatAiRecordTime(row.timestamp)}</span>
                </div>
                <div className="ai-record-title">{row.title}</div>
                {row.materialText || row.targetLabel ? (
                  <div className="ai-record-sub">
                    {row.materialText ? <span>{row.materialText}</span> : null}
                    {row.targetLabel ? <span>目标：{row.targetLabel}</span> : null}
                    <span className="mono">{row.rawId}</span>
                  </div>
                ) : (
                  <div className="ai-record-sub">
                    <span className="mono">{row.rawId}</span>
                  </div>
                )}
                {row.detailNote ? (
                  <div className={`ai-record-note${row.status.tone === "bad" ? " is-bad" : ""}`}>
                    {row.detailNote}
                  </div>
                ) : null}
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export default AiTaskRecordsCard;
