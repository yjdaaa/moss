import React from "react";
import {
  FEEDBACK_SYMPTOM_CHIPS,
  FEEDBACK_TYPE_LABELS,
  formatFeedbackParamsText,
  useEngraveFeedback,
} from "../../engrave/useEngraveFeedback.js";
import { feedbackSourceLabel } from "../../shared/engrave/feedbackView.js";
import { Button, CardBlock, Chip, Disclosure, Field, Row } from "../../ui/index.js";

/** 刻完觉得哪里不对：说一声就给出建议参数，采用前先看数字，只生成新预览，不会自己开刻。 */
export function DrawFeedback({ workflowId, origin = null, disabled, onAdopt }) {
  const { text, setText, applyChip, history, busy, error, submit, adopt } = useEngraveFeedback({ workflowId, disabled, onAdopt });
  const words = text.split(/[，,；;\s]+/);
  return (
    <Disclosure id="draw-feedback-fold" title="刻得不满意" summary="太浅、发黑、没切透" keepMounted>
      <CardBlock className="m-draw-feedback">
        <div role="group" aria-label="哪里不满意">
          {FEEDBACK_SYMPTOM_CHIPS.map((chip) => (
            <Chip key={chip} active={words.includes(chip)} disabled={busy || disabled} onClick={() => applyChip(chip)}>{chip}</Chip>
          ))}
        </div>
        <Field type="textarea" aria-label="加工效果反馈" rows={2} maxLength={2000} placeholder="也可以自己说，比如：字太浅，边缘清楚"
          value={text} disabled={busy || disabled} onChange={setText} />
        <Button size="sm" disabled={busy || disabled || !text.trim()} onClick={() => void submit()}>{busy ? "正在想…" : "看看怎么改"}</Button>
        {error && <p className="is-warn" role="alert">{String(error)}</p>}
      </CardBlock>
      {[...history].reverse().concat(origin ? [origin] : []).map((entry) => {
        const cut = entry.target_stage === "border_cut" ? "外框切割：" : "";
        return <Row key={entry.feedback_id} title={FEEDBACK_TYPE_LABELS[entry.feedback_type] || "未知"} subtitle={<>
          <span>{entry.feedback_text}</span><br />
          <span>{cut}原来 {formatFeedbackParamsText(entry.original_params)}</span><br />
          <span>{cut}建议 {entry.suggested_params ? formatFeedbackParamsText(entry.suggested_params) : "不用改"}</span>
          {entry.adopted_params && <><br /><span>已采用 {formatFeedbackParamsText(entry.adopted_params)}</span></>}
          {entry.fallback_reason && <><br /><span>{entry.fallback_reason}</span></>}
          <br /><span>由 {feedbackSourceLabel(entry)} 判断{entry.decision?.confidence != null ? `，把握 ${Math.round(entry.decision.confidence * 100)}%` : ""}</span>
        </>} trailing={entry.can_adopt && entry.workflow_id === workflowId
          ? <Button size="sm" disabled={busy || disabled} onClick={() => adopt(entry)}>{entry.adopted_params ? "打开新预览" : "照这个来"}</Button> : null} />;
      })}
    </Disclosure>
  );
}
