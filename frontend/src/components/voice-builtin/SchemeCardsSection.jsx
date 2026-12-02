import React, { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { showAlert } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import {
  SCHEME_NEED_DOWNLOAD_TEXT,
  VOICE_SCHEME_CARDS,
  buildAiBenchPrompt,
  comboMissingModels,
  comboModelIds,
  comboPatch,
  readSchemeLatencies,
  schemeCardView,
  schemeComboKey,
  syncSchemeLatenciesFromStatus,
  voiceErrorText,
  writeSchemeLatency,
} from "../../voiceState.js";
import { restartEffect } from "./shared.js";

/**
 * 本地模型区域顶部的「一键套用方案」卡片组（内置语音技术书 n165）：
 * 只用 MOSS 现有本地模型 ID，大模型沿用当前配置；缺模型自动下载并套用，单卡试跑结果缓存在浏览器本地。
 */
export function SchemeCardsSection({ builtin, onApplied }) {
  const { status, busy, refresh, setStatus, setBusy } = builtin;
  const models = Array.isArray(status?.local?.models) ? status.local.models : [];

  const [latencies, setLatencies] = useState(() => readSchemeLatencies());
  const [activeBatch, setActiveBatch] = useState(null);
  const [startingId, setStartingId] = useState("");
  const [applyingId, setApplyingId] = useState("");
  const [testingId, setTestingId] = useState("");
  const [errors, setErrors] = useState({});
  const [notes, setNotes] = useState({});
  const [issueNote, setIssueNote] = useState("");
  const [copiedDiagnose, setCopiedDiagnose] = useState(false);
  const applyingGuardRef = useRef(false);
  const diagnoseCopyTimerRef = useRef(null);
  const onAppliedRef = useRef(onApplied);
  onAppliedRef.current = onApplied;

  useEffect(() => () => {
    if (diagnoseCopyTimerRef.current) clearTimeout(diagnoseCopyTimerRef.current);
  }, []);

  // 将真机对话新增的有效轮次耗时同步写入浏览器本地记录（与后端落盘文件双保险）
  useEffect(() => {
    if (!Array.isArray(status?.timings) || status.timings.length === 0) return;
    setLatencies((prev) => syncSchemeLatenciesFromStatus(prev, status));
  }, [status]);

  const applySchemeNow = async (scheme) => {
    if (applyingGuardRef.current) return;
    applyingGuardRef.current = true;
    setApplyingId(scheme.id);
    setBusy(`local-save-scheme-${scheme.id}`);
    try {
      const patch = comboPatch(scheme);
      const next = await voiceApi.localSave(patch);
      if (next) {
        setStatus(next);
        onAppliedRef.current?.(next, patch);
      }
      setErrors((prev) => {
        const copy = { ...prev };
        delete copy[scheme.id];
        return copy;
      });
      setNotes((prev) => ({ ...prev, [scheme.id]: restartEffect(next) }));
    } catch (err) {
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      applyingGuardRef.current = false;
      setApplyingId("");
      setBusy("");
    }
  };

  // 等待后台下载期间加密轮询，保证进度百分比及时更新并在全部下完后立即套用
  useEffect(() => {
    if (!activeBatch || !refresh) return undefined;
    const timer = setInterval(() => {
      if (typeof document === "undefined" || !document.hidden) {
        void refresh();
      }
    }, 800);
    return () => clearInterval(timer);
  }, [activeBatch, refresh]);

  // 监听后台下载完成或失败，自动套用目标方案
  useEffect(() => {
    if (!activeBatch || startingId) return;
    const scheme = VOICE_SCHEME_CARDS.find((item) => item.id === activeBatch.id);
    if (!scheme) {
      setActiveBatch(null);
      return;
    }
    const list = Array.isArray(status?.local?.models) ? status.local.models : [];
    if (list.length === 0) return;

    const requiredIds = comboModelIds(scheme);
    const failed = list.find(
      (m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed",
    );
    if (failed) {
      setActiveBatch(null);
      setErrors((prev) => ({
        ...prev,
        [scheme.id]: failed.progress?.message || `${failed.label || failed.id} 下载失败，请检查网络后重试`,
      }));
      return;
    }
    const cancelled = list.find(
      (m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "cancelled",
    );
    if (cancelled) {
      setActiveBatch(null);
      return;
    }
    if (comboMissingModels(scheme, list).length === 0) {
      setActiveBatch(null);
      void applySchemeNow(scheme);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, activeBatch, startingId]);

  const handleUse = async (scheme) => {
    setErrors((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setNotes((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });

    const missing = comboMissingModels(scheme, models);
    if (missing.length === 0) {
      await applySchemeNow(scheme);
      return;
    }

    const batchIds = missing.map((m) => m.id);
    setActiveBatch({ id: scheme.id, batchIds });
    setStartingId(scheme.id);
    const toStart = missing.filter((m) => !m.downloading);
    try {
      let latestStatus = status;
      if (toStart.length > 0) {
        const results = await Promise.all(toStart.map((m) => voiceApi.localDownload(m.id)));
        for (const res of results) {
          if (res) latestStatus = res;
        }
        if (latestStatus && latestStatus !== status) {
          setStatus(latestStatus);
        }
      }
      const latestModels = Array.isArray(latestStatus?.local?.models) ? latestStatus.local.models : models;
      if (latestModels.length > 0 && comboMissingModels(scheme, latestModels).length === 0) {
        setActiveBatch(null);
        setStartingId("");
        await applySchemeNow(scheme);
        return;
      }
    } catch (err) {
      setActiveBatch(null);
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      setStartingId("");
    }
  };

  const handleTest = async (scheme) => {
    const missing = comboMissingModels(scheme, models);
    if (missing.length > 0) {
      setErrors((prev) => {
        const copy = { ...prev };
        delete copy[scheme.id];
        return copy;
      });
      setNotes((prev) => ({ ...prev, [scheme.id]: SCHEME_NEED_DOWNLOAD_TEXT }));
      return;
    }

    setErrors((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setNotes((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setTestingId(scheme.id);
    try {
      const res = await voiceApi.builtinModelsTest("chain", { local_override: comboPatch(scheme) });
      if (res?.ok && typeof res.first_audio_ms === "number" && Number.isFinite(res.first_audio_ms)) {
        const key = schemeComboKey(scheme, status);
        setLatencies((prev) => writeSchemeLatency(key, res.first_audio_ms, globalThis.localStorage, prev));
        void refresh?.();
      } else {
        setErrors((prev) => ({
          ...prev,
          [scheme.id]: String(res?.detail || "试跑未通过，请先检查上方大模型配置").trim(),
        }));
      }
    } catch (err) {
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      setTestingId("");
    }
  };

  const handleCopyDiagnose = async () => {
    const prompt = buildAiBenchPrompt(status, "audit_recent", { issueNote });
    try {
      await navigator.clipboard.writeText(prompt);
      setCopiedDiagnose(true);
      if (diagnoseCopyTimerRef.current) clearTimeout(diagnoseCopyTimerRef.current);
      diagnoseCopyTimerRef.current = setTimeout(() => setCopiedDiagnose(false), 2500);
    } catch {
      await showAlert("无法写入剪贴板，请检查系统剪贴板权限", { title: "复制失败", tone: "error" });
    }
  };

  return (
    <div className="voice-scheme-section" id="voice-scheme-cards">
      <div className="voice-scheme-head">
        <b>一键套用方案</b>
      </div>
      <div className="voice-scheme-grid">
        {VOICE_SCHEME_CARDS.map((scheme) => {
          const view = schemeCardView(scheme, status, {
            latencies,
            activeBatch,
            startingId,
            applyingId,
            testingId,
            errors,
            notes,
            busy,
          });
          return (
            <div
              key={view.id}
              id={`voice-scheme-card-${view.id}`}
              className={`voice-scheme-card${view.active ? " is-active" : ""}`}
            >
              <b className="voice-scheme-title">{view.title}</b>
              <div className="voice-scheme-models">
                {view.modelSegments.map((seg) => (
                  <span className="voice-scheme-seg" key={seg}>
                    {seg}
                  </span>
                ))}
              </div>
              {view.sceneNote && (
                <div className="voice-scheme-pub" id={`voice-scheme-desc-${view.id}`}>
                  {view.sceneNote}
                </div>
              )}
              <div
                className={`voice-scheme-measured${view.measured ? " is-measured" : ""}`}
                id={`voice-scheme-measured-${view.id}`}
                data-source={view.measuredSource}
                title={view.measuredHint || undefined}
              >
                {view.measuredText}
              </div>
              {view.errorText && (
                <div className="voice-scheme-feedback voice-bad" id={`voice-scheme-error-${view.id}`} role="alert">
                  {view.errorText}
                </div>
              )}
              {!view.errorText && view.noteText && (
                <div className="voice-scheme-feedback voice-muted" id={`voice-scheme-note-${view.id}`} role="status">
                  {view.noteText}
                </div>
              )}
              <div className="voice-scheme-actions">
                <button
                  type="button"
                  className={`btn ${view.primaryButton.state === "active" ? "btn-ghost" : "btn-primary"} btn-sm`}
                  id={`voice-scheme-apply-${view.id}`}
                  disabled={view.primaryButton.disabled}
                  onClick={() => void handleUse(scheme)}
                >
                  {view.primaryButton.label}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  id={`voice-scheme-test-${view.id}`}
                  disabled={view.testButton.disabled}
                  onClick={() => void handleTest(scheme)}
                >
                  {view.testButton.label}
                </button>
              </div>
            </div>
          );
        })}
      </div>
      <div className="voice-scheme-diagnose-bar" id="voice-scheme-diagnose-bar">
        <input
          type="text"
          className="text-input voice-scheme-issue-input"
          id="voice-scheme-issue-input"
          maxLength={240}
          value={issueNote}
          onChange={(e) => setIssueNote(e.target.value)}
          aria-label="试跑或对话遇到的问题说明（可选）"
          placeholder="试跑或对话觉得哪里不对？写在这（可选，如：有点 AI 味、老插嘴、回得慢）"
        />
        <button
          type="button"
          className="btn btn-ghost btn-sm voice-scheme-diagnose-btn"
          id="voice-scheme-copy-diagnose"
          onClick={() => void handleCopyDiagnose()}
        >
          {copiedDiagnose ? <Check size={13} /> : <Copy size={13} />}
          <span>{copiedDiagnose ? "已复制，发给 AI 即可" : "复制 AI 排查提示词（只读）"}</span>
        </button>
      </div>
    </div>
  );
}
