import React, { useEffect, useRef, useState } from "react";
import { Check, MessageSquare, RefreshCw } from "lucide-react";
import { getJson, postJson } from "../api/client.js";
import { showConfirm } from "../appDialog.js";
import { feedbackSourceLabel } from "../feedbackView.js";

const labels = {
  too_dark: "过焦或过深", too_light: "过浅", not_cut_through: "未切透",
  rough_edge: "毛边", broken_line: "断线", acceptable: "效果正常", unknown: "需要补充反馈",
};

export const FEEDBACK_SYMPTOM_CHIPS = ["刻太浅", "发黑过焦", "没切透", "边缘断线", "毛边"];

/** 点击症状快捷胶囊时填入输入框：为空直接填入，已有内容且未包含该词时以中文逗号追加，不重复堆叠。 */
export function applyFeedbackChip(currentText, chip) {
  const base = String(currentText ?? "").trim();
  const label = String(chip ?? "").trim();
  if (!label) return base;
  if (!base) return label;
  const parts = base.split(/[，,；;\s]+/).filter(Boolean);
  if (parts.includes(label)) return base;
  return `${base}，${label}`;
}

function paramsText(params) {
  if (!params) return "未采用";
  const power = Number(params.laser_max_power);
  const scale = Number(params.power_scale) > 0 ? Number(params.power_scale) : 1000;
  const pct = Number.isFinite(power) ? `${Number(((power * 100) / scale).toFixed(1))}%` : `S${params.laser_max_power}`;
  const feed = Number.isFinite(Number(params.feed_rate)) ? `${Math.round(Number(params.feed_rate))} mm/min` : `${params.feed_rate} mm/min`;
  const passes = Number.isFinite(Number(params.passes)) ? `${Math.round(Number(params.passes))} 遍` : `${params.passes} 遍`;
  return `功率 ${pct} · ${feed} · ${passes}`;
}

export function FeedbackPanel({ workflowId, origin = null, disabled = false, showHeading = true, onAdopt }) {
  const [text, setText] = useState("");
  const [history, setHistory] = useState([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);

  useEffect(() => {
    const token = ++generation.current;
    setHistory([]);
    setText("");
    setError("");
    setBusy(Boolean(workflowId));
    if (workflowId) {
      getJson(`/api/feedback/history?workflow_id=${encodeURIComponent(workflowId)}`).then((res) => {
        if (generation.current !== token) return;
        if (res.ok && res.data?.success) setHistory(res.data.result.feedback_history || []);
        else setError(res.data?.result || "历史读取失败");
        setBusy(false);
      });
    }
    // 计数器不是 DOM 节点：清理时作废进行中的请求（经局部别名访问同一个 ref）
    const counter = generation;
    return () => { counter.current++; };
  }, [workflowId]);

  async function submit(event) {
    event.preventDefault();
    if (busy || disabled || !text.trim()) return;
    const token = generation.current;
    setBusy(true);
    setError("");
    const res = await postJson("/api/feedback", { workflow_id: workflowId, feedback_text: text.trim() });
    if (generation.current !== token) return;
    if (res.ok && res.data?.success) {
      setHistory((items) => [...items, res.data.result]);
      setText("");
    } else setError(res.data?.result || "反馈失败");
    setBusy(false);
  }

  async function adopt(entry) {
    const token = generation.current;
    setBusy(true);
    setError("");
    try {
      const isBorderCut = entry.target_stage === "border_cut";
      const confirmBody = isBorderCut
        ? `新预览外框切割参数（内文雕刻不变）：${paramsText(entry.suggested_params)}`
        : `新预览参数：${paramsText(entry.suggested_params)}`;
      const confirmed = await showConfirm(confirmBody, {
        title: "采用建议并生成新预览", confirmText: "生成预览",
      });
      if (!confirmed || token !== generation.current) return;
      const res = await postJson("/api/feedback/accept", {
        workflow_id: workflowId, feedback_id: entry.feedback_id, confirmed: true,
      });
      if (token !== generation.current) return;
      if (!res.ok || !res.data?.success) throw new Error(res.data?.result || "采用失败");
      setHistory((items) => items.map((item) => item.feedback_id === entry.feedback_id ? res.data.result : item));
      const preview = await postJson("/api/workflow", {
        action: "status", workflow_id: res.data.result.adopted_workflow_id,
      });
      if (token !== generation.current) return;
      if (!preview.ok || !preview.data?.success) throw new Error("新预览读取失败，可从历史记录重试打开");
      await onAdopt(preview.data.result);
    } catch (e) {
      if (token === generation.current) setError(e.message);
    } finally {
      if (token === generation.current) setBusy(false);
    }
  }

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
                onClick={() => setText((prev) => applyFeedbackChip(prev, chip))}
              >
                {chip}
              </button>
            );
          })}
        </div>
        <textarea aria-label="加工效果反馈" value={text} maxLength={2000}
          onChange={(event) => setText(event.target.value)} disabled={busy || disabled}
          placeholder="例如：文字太浅，边缘清晰" rows={3} />
        <button className="btn btn-ghost" disabled={busy || disabled || !text.trim()}>
          <MessageSquare size={15} />{busy ? "处理中..." : "提交反馈"}
        </button>
      </form>
      {error && <p role="alert">{String(error)}</p>}
      <div className="feedback-history">
        {[...history].reverse().concat(origin ? [origin] : []).map((entry) => (
          <details key={entry.feedback_id} open>
            <summary>{labels[entry.feedback_type] || "未知"} · {feedbackSourceLabel(entry)}</summary>
            <p>{entry.feedback_text}</p>
            {entry.fallback_reason && <p className="feedback-muted">{entry.fallback_reason}</p>}
            <dl>
              <dt>{entry.target_stage === "border_cut" ? "原参数（外框切割）" : "原参数"}</dt><dd>{paramsText(entry.original_params)}</dd>
              <dt>{entry.target_stage === "border_cut" ? "建议参数（外框切割）" : "建议参数"}</dt><dd>{entry.suggested_params ? paramsText(entry.suggested_params) : "不调整"}</dd>
              {entry.adopted_params ? <><dt>已采用</dt><dd>{paramsText(entry.adopted_params)}</dd></> : null}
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
