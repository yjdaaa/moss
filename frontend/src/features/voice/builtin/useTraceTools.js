import { useCallback, useEffect, useRef, useState } from "react";
import { showAlert, showChoice } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  inferIssueTypeFromNote,
  traceIssueDisplayLabel,
  voiceErrorText,
  voiceInputSourceView,
} from "../../../shared/voice/voiceState.js";

/**
 * 切换问题类型（n152 / n153）：先撤回上一个类型自动填的期望，再按新类型补默认值；用户手填过的值不覆盖。
 */
export function applyIssueType(prev, type, auto) {
  const next = { ...prev, issueType: type, typeAuto: auto };
  if (prev.autoShouldReply) next.shouldReply = "";
  if (prev.autoLatency) next.maxLatencyMs = "";
  next.autoShouldReply = false;
  next.autoLatency = false;
  if ((type === "no_reply" || type === "false_trigger") && !next.shouldReply) {
    next.shouldReply = type === "no_reply" ? "true" : "false";
    next.autoShouldReply = true;
  }
  if (type === "too_slow" && !next.maxLatencyMs) {
    next.maxLatencyMs = "3000";
    next.autoLatency = true;
  }
  return next;
}

const EMPTY_ISSUE_FORM = {
  issueType: "",
  typeAuto: false,
  autoShouldReply: false,
  autoLatency: false,
  note: "",
  expectedText: "",
  expectedTool: "",
  shouldReply: "",
  maxLatencyMs: "",
};

/** 对话记录单轮排障工具钩子：听录音、划词纠偏、热词、测评真值、标记/取消问题。 */
export function useTraceTools({ builtin, surfaceVisible, traceKey, setFeedback, setSaving }) {
  const status = builtin?.status;
  const [selectedWord, setSelectedWord] = useState("");
  const [rightWord, setRightWord] = useState("");
  const [activeTrace, setActiveTrace] = useState(null);
  const [activeSelectionKey, setActiveSelectionKey] = useState("");
  const [audioUrls, setAudioUrls] = useState({});
  const [localLabels, setLocalLabels] = useState({});
  const [localIssues, setLocalIssues] = useState({});
  const [issueDraftKey, setIssueDraftKey] = useState("");
  const [issueTools, setIssueTools] = useState(false);
  const [issueForm, setIssueForm] = useState(EMPTY_ISSUE_FORM);
  const rightWordInputRef = useRef(null);
  const selectionFocusNonceRef = useRef(0);
  const [selectionFocusNonce, setSelectionFocusNonce] = useState(0);
  const audioElsRef = useRef(new Map());
  const pendingAutoPlayKeyRef = useRef("");

  useEffect(() => {
    if (!surfaceVisible) {
      pendingAutoPlayKeyRef.current = "";
      audioElsRef.current.forEach((el) => {
        try {
          if (el && !el.paused) el.pause();
        } catch {
          // 忽略释放异常
        }
      });
    }
  }, [surfaceVisible]);

  useEffect(() => {
    if (!selectionFocusNonce) return;
    rightWordInputRef.current?.focus?.({ preventScroll: true });
  }, [selectionFocusNonce]);

  useEffect(() => {
    const key = pendingAutoPlayKeyRef.current;
    if (!key || !audioUrls[key]) return;
    if (!surfaceVisible) {
      pendingAutoPlayKeyRef.current = "";
      return;
    }
    const el = audioElsRef.current.get(key);
    if (!el) return;
    pendingAutoPlayKeyRef.current = "";
    try {
      const p = el.play?.();
      if (p && typeof p.catch === "function") p.catch(() => {});
    } catch {
      // 浏览器自动播放受限时保留手动控件
    }
  }, [audioUrls, surfaceVisible]);

  const clearLoadedAudio = useCallback(() => {
    pendingAutoPlayKeyRef.current = "";
    audioElsRef.current.forEach((el) => {
      try {
        if (el && !el.paused) el.pause();
      } catch {
        // 忽略释放异常
      }
    });
    setAudioUrls({});
  }, []);

  const openSelectionForTrace = (trace, word, keyOverride = "") => {
    setSelectedWord(word);
    setActiveTrace(trace || null);
    setActiveSelectionKey(keyOverride || (trace ? traceKey(trace) : ""));
    setFeedback("");
    selectionFocusNonceRef.current += 1;
    setSelectionFocusNonce(selectionFocusNonceRef.current);
  };

  const cancelSelection = useCallback(() => {
    setSelectedWord("");
    setRightWord("");
    setActiveTrace(null);
    setActiveSelectionKey("");
  }, []);

  const captureSelection = (trace, keyOverride = "") => {
    const raw = String(globalThis.getSelection?.()?.toString?.() || "").trim();
    if (raw && [...raw].length <= 24 && !raw.includes("\n")) {
      openSelectionForTrace(trace, raw, keyOverride);
    }
  };

  const saveTraceGroundTruth = async (trace, referenceText, verifiedCorrect = false, silent = false) => {
    if (!trace || !trace.date || !referenceText) return;
    const srcView = voiceInputSourceView(trace);
    const key = traceKey(trace);
    try {
      await voiceApi.asrCorpusManage({
        action: "trace_label",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
        raw_text: trace.raw_asr || "",
        corrected_text: trace.corrected_asr || trace.raw_asr || "",
        reference_text: referenceText,
        input_source: srcView.key,
        verified_correct: verifiedCorrect,
      });
      setLocalLabels((prev) => ({ ...prev, [key]: referenceText }));
      if (!silent) setFeedback(`已将第 ${trace.turn} 轮标记为识别测评真值：「${referenceText}」（音源：${srcView.text}）`);
    } catch (error) {
      if (!silent) await showAlert(voiceErrorText(error), { title: "标记测评真值失败", tone: "error" });
    }
  };

  const toggleTraceAudio = async (trace, keyOverride = "") => {
    if (!trace?.date) return;
    const key = keyOverride || traceKey(trace);
    if (audioUrls[key]) {
      const el = audioElsRef.current.get(key);
      try {
        if (el && !el.paused) el.pause();
      } catch {
        // 忽略释放异常
      }
      setAudioUrls((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      return;
    }
    setSaving(true);
    try {
      const res = await voiceApi.asrCorpusManage({
        action: "trace_audio",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
      });
      if (res?.audio_data_url) {
        pendingAutoPlayKeyRef.current = key;
        setAudioUrls((prev) => ({ ...prev, [key]: res.audio_data_url }));
      }
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "读取本轮录音失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const addCorrection = async () => {
    const wrong = selectedWord.trim();
    const right = rightWord.trim();
    if (!wrong || !right) return;
    setSaving(true);
    setFeedback("");
    try {
      const current = Array.isArray(status?.local?.settings?.custom_asr_corrections)
        ? status.local.settings.custom_asr_corrections
        : [];
      const nextRules = [...current.filter((item) => !String(item).startsWith(`${wrong}=`)), `${wrong}=${right}`];
      const next = await voiceApi.localSave({ custom_asr_corrections: nextRules });
      if (next && builtin?.setStatus) builtin.setStatus(next);
      if (activeTrace?.date && activeTrace?.raw_asr) {
        const fullRef = activeTrace.raw_asr === wrong
          ? right
          : activeTrace.raw_asr.includes(wrong)
            ? activeTrace.raw_asr.replaceAll(wrong, right)
            : right;
        await saveTraceGroundTruth(activeTrace, fullRef, false, true);
      }
      setFeedback(`已添加同音纠偏：${wrong} → ${right}（若开启了完整过程记录，已同步写入该轮测评真值）`);
      cancelSelection();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "添加同音纠偏失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const addHotword = async (wordRaw) => {
    const word = String(wordRaw || selectedWord).trim();
    if (!word) return;
    setSaving(true);
    setFeedback("");
    try {
      const current = Array.isArray(status?.local?.settings?.custom_hotwords) ? status.local.settings.custom_hotwords : [];
      const nextWords = current.includes(word) ? current : [...current, word];
      const next = await voiceApi.localSave({ custom_hotwords: nextWords });
      if (next && builtin?.setStatus) builtin.setStatus(next);
      setFeedback(`已加入自定义热词：${word}（列表在“模型 › 对话体验”里管理）`);
      cancelSelection();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "添加热词失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const openIssueEditor = (trace, key, currentIssue, currentRefText) => {
    setIssueDraftKey(key);
    setIssueForm({
      ...EMPTY_ISSUE_FORM,
      issueType: currentIssue?.type || "",
      note: currentIssue?.note || "",
      expectedText: currentIssue?.expected_text || currentRefText || "",
      expectedTool: currentIssue?.expected_tool || "",
      shouldReply: currentIssue?.should_reply === true ? "true" : currentIssue?.should_reply === false ? "false" : "",
      maxLatencyMs: currentIssue?.max_latency_ms != null ? String(currentIssue.max_latency_ms) : "",
    });
    setFeedback("");
  };

  const saveTraceIssue = async (trace, key) => {
    if (!trace?.date) return;
    const note = issueForm.note.trim();
    const issueType = issueForm.issueType || (note ? inferIssueTypeFromNote(note) || "other" : "");
    if (!issueType) {
      await showAlert("请选一个问题类型，或用一句话写下这轮哪里不对。", { title: "还没说明问题", tone: "warning" });
      return;
    }
    const rawLatency = issueForm.maxLatencyMs.trim();
    let maxLatencyMs = null;
    if (rawLatency) {
      const parsed = Number(rawLatency);
      if (!Number.isInteger(parsed) || parsed < 100 || parsed > 120_000) {
        await showAlert("时延上限须为 100～120000 之间的整数毫秒，或留空。", { title: "参数不正确", tone: "warning" });
        return;
      }
      maxLatencyMs = parsed;
    }
    const srcView = voiceInputSourceView(trace);
    setSaving(true);
    setFeedback("");
    try {
      const res = await voiceApi.asrCorpusManage({
        action: "trace_mark_issue",
        date: trace.date,
        device_id: trace.device_id || "",
        session_id: trace.session_id || "",
        turn: trace.turn || 0,
        at_ms: trace.at_ms || 0,
        trace_audio_file: trace.trace_audio_file || "",
        raw_text: trace.raw_asr || "",
        corrected_text: trace.corrected_asr || trace.raw_asr || "",
        reply: trace.reply || "",
        spoken: trace.spoken || "",
        outcome: trace.outcome || "",
        tools: Array.isArray(trace.tools) ? trace.tools : [],
        input_source: srcView.key,
        issue_type: issueType,
        note,
        expected_text: issueForm.expectedText.trim() || null,
        expected_tool: issueForm.expectedTool.trim() || null,
        should_reply: issueForm.shouldReply === "true" ? true : issueForm.shouldReply === "false" ? false : null,
        max_latency_ms: maxLatencyMs,
      });
      const savedIssue = res?.label?.issue || {
        type: issueType, note,
        expected_text: issueForm.expectedText.trim() || null,
        expected_tool: issueForm.expectedTool.trim() || null,
        should_reply: issueForm.shouldReply === "true" ? true : issueForm.shouldReply === "false" ? false : null,
        max_latency_ms: maxLatencyMs, case_id: res?.case_id || "",
      };
      setLocalIssues((prev) => ({ ...prev, [key]: savedIssue }));
      if (issueForm.expectedText.trim()) setLocalLabels((prev) => ({ ...prev, [key]: issueForm.expectedText.trim() }));
      setIssueDraftKey("");
      await builtin?.refresh?.();
      setFeedback(`已标记第 ${trace.turn} 轮问题（${traceIssueDisplayLabel(savedIssue)}）并自动加入回归集${res?.case_id ? `（${res.case_id}）` : ""}`);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "标记问题失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  const unmarkTraceIssue = async (trace, key, currentIssue) => {
    if (!trace?.date) return;
    const choice = await showChoice(
      "取消该轮问题标记后，是否同时从回归集移出这条用例？\n点“保留在回归集”将仅取消本轮标记，回归集继续保留（可独立管理）；按 Esc 或关闭按钮则放弃本次操作。",
      { title: "取消问题标记", confirmText: "同时移出回归集", cancelText: "保留在回归集", tone: "warning" },
    );
    if (choice === "dismiss") return;
    const removeReg = choice === "confirm";
    setSaving(true);
    setFeedback("");
    try {
      await voiceApi.asrCorpusManage({
        action: "trace_unmark_issue",
        date: trace.date, device_id: trace.device_id || "", session_id: trace.session_id || "",
        turn: trace.turn || 0, at_ms: trace.at_ms || 0, trace_audio_file: trace.trace_audio_file || "",
        case_id: currentIssue?.case_id || "", remove_regression: Boolean(removeReg),
      });
      setLocalIssues((prev) => ({ ...prev, [key]: null }));
      if (issueDraftKey === key) setIssueDraftKey("");
      await builtin?.refresh?.();
      setFeedback(removeReg ? `已取消第 ${trace.turn} 轮问题标记并移出回归集` : `已取消第 ${trace.turn} 轮问题标记（回归集用例已保留）`);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "取消问题标记失败", tone: "error" });
    } finally {
      setSaving(false);
    }
  };

  return {
    selectedWord, setSelectedWord, rightWord, setRightWord, activeTrace, activeSelectionKey,
    audioUrls, localLabels, localIssues, issueDraftKey, setIssueDraftKey, issueTools,
    setIssueTools, issueForm, setIssueForm, rightWordInputRef, audioElsRef, clearLoadedAudio,
    openSelectionForTrace, cancelSelection, captureSelection, saveTraceGroundTruth,
    toggleTraceAudio, addCorrection, addHotword, openIssueEditor, saveTraceIssue, unmarkTraceIssue,
  };
}
