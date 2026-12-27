import React from "react";
import { Check, MessageSquare, RefreshCw } from "lucide-react";
import {
  FEEDBACK_SYMPTOM_CHIPS,
  FEEDBACK_TYPE_LABELS,
  applyFeedbackChip,
  formatFeedbackParamsText,
  useEngraveFeedback,
} from "../engrave/useEngraveFeedback.js";
import { feedbackSourceLabel } from "../shared/engrave/feedbackView.js";

export { FEEDBACK_SYMPTOM_CHIPS, applyFeedbackChip };

export function FeedbackPanel({ workflowId, origin = null, disabled = false, showHeading = true, onAdopt }) {
  const { text, setText, applyChip, history, busy, error, submit, adopt } = useEngraveFeedback({
    workflowId,
    disabled,
    onAdopt,
  });

  if (!workflowId) return null;
  return (
    <section className="feedback-panel" aria-label="加工反馈">
      {showHeading ? <h3><MessageSquare size={16} />加工反馈</h3> : null}
      <form onSubmit={submit}>
        <div className="feedback-chips" role="group" aria-label="常见症状快捷选择">
          {FEEDBACK_SYMPTOM_CHIPS.map((chip) => {
            const active = text.split(/[，,；;\s]+/).includes(chip);
            return (
              <button
                type="button"
                key={chip}
                className={`ob-chip feedback-chip${active ? " on" : ""}`}
                disabled={busy || disabled}
                onClick={() => applyChip(chip)}
              >
                {chip}
              </button>
            );
          })}
        </div>
        <textarea
          aria-label="加工效果反馈"
          value={text}
          maxLength={2000}
          onChange={(event) => setText(event.target.value)}
          disabled={busy || disabled}
          placeholder="例如：文字太浅，边缘清晰"
          rows={3}
        />
        <button className="btn btn-ghost" disabled={busy || disabled || !text.trim()}>
          <MessageSquare size={15} />{busy ? "处理中..." : "提交反馈"}
        </button>
      </form>
      {error && <p role="alert">{String(error)}</p>}
      <div className="feedback-history">
        {[...history].reverse().concat(origin ? [origin] : []).map((entry) => (
          <details key={entry.feedback_id} open>
            <summary>{FEEDBACK_TYPE_LABELS[entry.feedback_type] || "未知"} · {feedbackSourceLabel(entry)}</summary>
            <p>{entry.feedback_text}</p>
            {entry.fallback_reason && <p className="feedback-muted">{entry.fallback_reason}</p>}
            <dl>
              <dt>{entry.target_stage === "border_cut" ? "原参数（外框切割）" : "原参数"}</dt>
              <dd>{formatFeedbackParamsText(entry.original_params)}</dd>
              <dt>{entry.target_stage === "border_cut" ? "建议参数（外框切割）" : "建议参数"}</dt>
              <dd>{entry.suggested_params ? formatFeedbackParamsText(entry.suggested_params) : "不调整"}</dd>
              {entry.adopted_params ? <><dt>已采用</dt><dd>{formatFeedbackParamsText(entry.adopted_params)}</dd></> : null}
            </dl>
            {entry.decision?.confidence != null && <p className="feedback-muted">判断置信度 {Math.round(entry.decision.confidence * 100)}%</p>}
            {entry.can_adopt && entry.workflow_id === workflowId && (
              <button type="button" className="btn btn-ghost" disabled={busy || disabled} onClick={() => adopt(entry)}>
                {entry.adopted_params ? <Check size={15} /> : <RefreshCw size={15} />}
                {entry.adopted_params ? "打开已生成预览" : "采用并生成新预览"}
              </button>
            )}
          </details>
        ))}
      </div>
    </section>
  );
}
