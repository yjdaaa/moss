import React, { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown, History, RefreshCw } from "lucide-react";
import { Button, CardBlock, Empty, Group, Picker, Pill, Row, Segmented, Spinner, Warn } from "../../../ui/index.js";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../../api/client.js";
import { hasDesktopSession } from "../../api/authSession.js";
import {
  AI_RECORD_SOURCES,
  AI_RECORD_TABS,
  buildAiRecordsView,
  formatAiRecordTime,
} from "../aiCenterState.js";
import { useRecordFilters } from "../../voice/useRecordFilters.js";
import { useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";

function recordTone(tone) {
  if (tone === "ok" || tone === "warn" || tone === "bad") return tone;
  return "neutral";
}

/**
 * AI 中心 · 「AI 任务记录」（r109 二期）：
 * - 按 AI 来源统一展示最近由 AI 生成的雕刻任务（`POST /api/workflow {action:"recent"}`）
 *   与桌面端审批记录（`GET /v1/approvals?status=all`，仅桌面会话可读）；
 * - 严格只读：批准、急停与开始加工仍在全局审批卡和对应操作页完成，本列表不触发硬件动作。
 */
export function AiTaskRecordsCard() {
  const surfaceVisible = useVoiceSurfaceVisible();
  const desktopAvailable = hasDesktopSession();

  const [params, change] = useRecordFilters();
  const tab = params.get("tab");
  const source = params.get("source");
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
  const tabs = AI_RECORD_TABS.filter((item) => item.id !== "approvals" || desktopAvailable);
  const effectiveTab = tabs.some((item) => item.id === tab) ? tab : "all";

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

  const anchor = useRef(null);
  const [open, setOpen] = useState(false);
  const hasRecords = view.counts.all > 0;
  const filtered = effectiveSource !== "all" || effectiveTab !== "all";
  const currentSourceLabel = visibleSources.find((item) => item.id === effectiveSource)?.label || "全部来源";

  return (
    <div className="m-advanced-stack" id="ai-task-records">
      <Segmented
        label="记录类型筛选"
        value={effectiveTab}
        onChange={(value) => change("tab", value)}
        options={tabs.map(({ id, label }) => ({
          value: id,
          label: (
            <span id={`ai-records-tab-${id}`}>
              {label}
              {hasRecords ? ` ${view.counts[id]}` : ""}
            </span>
          ),
        }))}
      />

      <Group>
        <Row
          title="来源"
          trailing={(
            <div className="m-advanced-actions">
              <Button
                ref={anchor}
                size="sm"
                variant="sec"
                id="ai-records-source"
                aria-haspopup="dialog"
                onClick={() => setOpen(true)}
              >
                <span>{currentSourceLabel}</span>
                <ChevronDown aria-hidden="true" />
              </Button>
              <Button
                size="sm"
                variant="sec"
                id="ai-records-refresh"
                icon={<RefreshCw aria-hidden="true" />}
                busy={loading}
                onClick={() => void refresh()}
              >
                刷新
              </Button>
            </div>
          )}
        />
        <Picker
          open={open}
          onClose={() => setOpen(false)}
          anchorRef={anchor}
          title="按 AI 来源筛选"
          value={effectiveSource}
          onSelect={(value) => change("source", value)}
          options={visibleSources.map((item) => ({ value: item.id, label: item.label }))}
        />
      </Group>

      {(hasRecords || !desktopAvailable) ? (
        <p className="m-advanced-note" id="ai-records-meta">
          {hasRecords ? "最近 50 条 AI 任务 · " : ""}
          {view.approvalNote}
        </p>
      ) : null}

      {view.counts.pendingApprovals > 0 ? (
        <Warn tone="warn">
          {view.counts.pendingApprovals} 项待审批（截至上次刷新，请到对应审批处处理）
        </Warn>
      ) : null}

      {workflowError ? (
        <Warn tone="error" id="ai-records-wf-error">
          读取 AI 任务失败：{workflowError}
        </Warn>
      ) : null}

      {desktopAvailable && approvalsError ? (
        <Warn tone="error" id="ai-records-apr-error">
          读取审批记录失败：{approvalsError}
        </Warn>
      ) : null}

      {!loadedOnce ? (
        <Group>
          <CardBlock>
            <Spinner label="正在读取最近的 AI 任务与审批记录…" />
          </CardBlock>
        </Group>
      ) : view.items.length === 0 ? (
        !activeTabFailed ? (
          <Group>
            <Empty
              id="ai-records-empty"
              icon={<History />}
              title={filtered ? "没有符合条件的记录" : "还没有记录"}
              detail={filtered ? "切回全部来源或全部类型查看。" : "通过小智或接入点下发任务后，记录会显示在这里。"}
            />
          </Group>
        ) : null
      ) : (
        <Group id="ai-records-list">
          {view.items.map((row) => (
            <Row
              key={row.id}
              data-record-type={row.recordType}
              data-source={row.source}
              title={row.title}
              trailing={<Pill tone={recordTone(row.status.tone)}>{row.status.label}</Pill>}
              subtitle={(
                <>
                  {row.typeLabel} · {row.sourceLabel} · {formatAiRecordTime(row.timestamp)}
                  {(row.materialText || row.targetLabel) && <>
                    <br />
                    {[row.materialText, row.targetLabel && `目标：${row.targetLabel}`].filter(Boolean).join(" · ")}
                  </>}
                  {row.detailNote ? (
                    <span className={row.status.tone === "bad" ? "m-advanced-alert" : undefined}>
                      <br />
                      {row.detailNote}
                    </span>
                  ) : null}
                  <details>
                    <summary>详情</summary>
                    编号：{row.rawId}
                    {row.fullSummary && row.fullSummary !== row.title && <><br />摘要：{row.fullSummary}</>}
                    {row.errorCode && <><br />错误码：{row.errorCode}</>}
                  </details>
                </>
              )}
            />
          ))}
        </Group>
      )}
    </div>
  );
}

export default AiTaskRecordsCard;
