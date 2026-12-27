import { useCallback, useEffect, useRef, useState } from "react";
import { getJson, postJson } from "../api/client.js";
import { showConfirm } from "../ui/appDialog.js";

export const FEEDBACK_TYPE_LABELS = {
  too_dark: "过焦或过深",
  too_light: "过浅",
  not_cut_through: "未切透",
  rough_edge: "毛边",
  broken_line: "断线",
  acceptable: "效果正常",
  unknown: "需要补充反馈",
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

export function formatFeedbackParamsText(params) {
  if (!params) return "未采用";
  const power = Number(params.laser_max_power);
  const scale = Number(params.power_scale) > 0 ? Number(params.power_scale) : 1000;
  const pct = Number.isFinite(power) ? `${Number(((power * 100) / scale).toFixed(1))}%` : `S${params.laser_max_power}`;
  const feed = Number.isFinite(Number(params.feed_rate))
    ? `${Math.round(Number(params.feed_rate))} mm/min`
    : `${params.feed_rate} mm/min`;
  const passes = Number.isFinite(Number(params.passes))
    ? `${Math.round(Number(params.passes))} 遍`
    : `${params.passes} 遍`;
  return `功率 ${pct} · ${feed} · ${passes}`;
}

/**
 * 加工反馈与调参建议 Hook：
 * - 按 `generation` 序号防止切任务后旧响应覆盖；
 * - 采用建议必经确认框，只生成新预览，绝不自动下发硬件。
 */
export function useEngraveFeedback({
  workflowId,
  disabled = false,
  onAdopt = null,
  getJsonFn = getJson,
  postJsonFn = postJson,
  showConfirmFn = showConfirm,
} = {}) {
  const [text, setText] = useState("");
  const [history, setHistory] = useState([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);

  const textRef = useRef(text);
  const busyRef = useRef(busy);
  const disabledRef = useRef(disabled);
  const onAdoptRef = useRef(onAdopt);
  const getJsonRef = useRef(getJsonFn);
  const postJsonRef = useRef(postJsonFn);
  const showConfirmRef = useRef(showConfirmFn);
  textRef.current = text;
  busyRef.current = busy;
  disabledRef.current = disabled;
  onAdoptRef.current = onAdopt;
  getJsonRef.current = getJsonFn;
  postJsonRef.current = postJsonFn;
  showConfirmRef.current = showConfirmFn;

  useEffect(() => {
    const token = ++generation.current;
    setHistory([]);
    setText("");
    setError("");
    busyRef.current = Boolean(workflowId);
    setBusy(Boolean(workflowId));
    if (workflowId) {
      getJsonRef.current(`/api/feedback/history?workflow_id=${encodeURIComponent(workflowId)}`).then((res) => {
        if (generation.current !== token) return;
        if (res?.ok && res.data?.success) setHistory(res.data.result.feedback_history || []);
        else setError(res?.data?.result || "历史读取失败");
        busyRef.current = false;
        setBusy(false);
      });
    }
    const counter = generation;
    return () => {
      counter.current += 1;
    };
  }, [workflowId]);

  const applyChip = useCallback((chip) => {
    setText((prev) => applyFeedbackChip(prev, chip));
  }, []);

  const submit = useCallback(
    async (eventOrText = null) => {
      let overrideText = null;
      if (eventOrText && typeof eventOrText === "object" && typeof eventOrText.preventDefault === "function") {
        eventOrText.preventDefault();
      } else if (typeof eventOrText === "string") {
        overrideText = eventOrText;
      }
      const trimmed = String(overrideText ?? textRef.current ?? "").trim();
      if (busyRef.current || disabledRef.current || !workflowId || !trimmed) return null;
      const token = generation.current;
      busyRef.current = true;
      setBusy(true);
      setError("");
      const res = await postJsonRef.current("/api/feedback", { workflow_id: workflowId, feedback_text: trimmed });
      if (generation.current !== token) return null;
      busyRef.current = false;
      setBusy(false);
      if (res?.ok && res.data?.success) {
        setHistory((items) => [...items, res.data.result]);
        if (overrideText === null) setText("");
        return res.data.result;
      }
      setError(res?.data?.result || "反馈失败");
      return null;
    },
    [workflowId],
  );

  const adopt = useCallback(
    async (entry) => {
      if (!entry || !workflowId || disabledRef.current) return null;
      const token = generation.current;
      busyRef.current = true;
      setBusy(true);
      setError("");
      try {
        const isBorderCut = entry.target_stage === "border_cut";
        const confirmBody = isBorderCut
          ? `新预览外框切割参数（内文雕刻不变）：${formatFeedbackParamsText(entry.suggested_params)}`
          : `新预览参数：${formatFeedbackParamsText(entry.suggested_params)}`;
        const confirmed = await showConfirmRef.current(confirmBody, {
          title: "采用建议并生成新预览",
          confirmText: "生成预览",
        });
        if (!confirmed || token !== generation.current) return null;
        const res = await postJsonRef.current("/api/feedback/accept", {
          workflow_id: workflowId,
          feedback_id: entry.feedback_id,
          confirmed: true,
        });
        if (token !== generation.current) return null;
        if (!res?.ok || !res.data?.success) throw new Error(res?.data?.result || "采用失败");
        setHistory((items) => items.map((item) => (item.feedback_id === entry.feedback_id ? res.data.result : item)));
        const preview = await postJsonRef.current("/api/workflow", {
          action: "status",
          workflow_id: res.data.result.adopted_workflow_id,
        });
        if (token !== generation.current) return null;
        if (!preview?.ok || !preview.data?.success) throw new Error("新预览读取失败，可从历史记录重试打开");
        await onAdoptRef.current?.(preview.data.result);
        return preview.data.result;
      } catch (e) {
        if (token === generation.current) setError(e.message);
        return null;
      } finally {
        if (token === generation.current) {
          busyRef.current = false;
          setBusy(false);
        }
      }
    },
    [workflowId],
  );

  return {
    text,
    setText,
    applyChip,
    history,
    busy,
    error,
    submit,
    adopt,
  };
}
