// InlineSlotConfigurator 单槽测试连接与 TTS 试听播放钩子（只测目标模型，不保存不切换，支持中止与清理）。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { measureModel } from "../modelTestHistory.js";
import {
  aiProviderErrorMessage,
  protocolSupportsHttpTest,
  slotSupportsModelProbe,
  testAiProvider,
} from "../aiProviders.js";
import {
  PREVIEW_AUDIO_DATA_URL,
  buildVoiceTtsProbeExtras,
  slotTestTargetKey,
} from "./slotConfigHelpers.js";

export function useSlotModelTest({
  slotId,
  effectiveForEdit,
  isReadonly,
  showTestButton,
  isBound,
  boundProvider,
  currentBinding,
  pendingSelection,
  pendingProvider,
  pendingPlan,
  ttsVoiceDraft,
  ttsSpeedDraft,
  ttsPromptDraft,
}) {
  const [testResult, setTestResult] = useState(null);
  const [testingTargetKey, setTestingTargetKey] = useState("");
  const [previewPlaying, setPreviewPlaying] = useState(false);
  const [previewHint, setPreviewHint] = useState("");
  const testRequestGenRef = useRef(0);
  const testAbortRef = useRef(null);
  const audioRef = useRef(null);

  const releasePreviewAudio = useCallback(() => {
    const audio = audioRef.current;
    audioRef.current = null;
    if (!audio) return;
    audio.onended = null;
    audio.onerror = null;
    try {
      audio.pause();
    } catch {
      // 媒体元素已被浏览器回收时，停播失败不必再抛。
    }
  }, []);

  const testTarget = useMemo(() => {
    if (pendingSelection) {
      const forEdit = Boolean(pendingSelection.forEdit);
      const modelId = forEdit && !pendingSelection.modelId
        ? String(currentBinding?.model_id || "")
        : String(pendingSelection.modelId || "");
      let untestableReason = "";
      if (!pendingProvider) {
        untestableReason = "所选服务商已不可用，请取消后重选";
      } else if (!pendingProvider.enabled) {
        untestableReason = `服务商「${pendingProvider.name}」已停用，请先重新启用或取消`;
      } else if (pendingPlan?.error) {
        untestableReason = pendingPlan.error;
      } else if (!modelId) {
        untestableReason = "请先选择要测试的模型";
      }
      return {
        provider: pendingProvider,
        modelId,
        forEdit,
        untestable: Boolean(untestableReason),
        untestableReason,
      };
    }
    if (isBound && boundProvider?.enabled) {
      const forEdit = effectiveForEdit;
      const modelId = forEdit
        ? String(currentBinding.extras?.edit_model_id || currentBinding.model_id || "")
        : String(currentBinding.model_id || "");
      if (modelId) {
        return {
          provider: boundProvider,
          modelId,
          forEdit,
          untestable: false,
          untestableReason: "",
        };
      }
    }
    return null;
  }, [pendingSelection, pendingProvider, pendingPlan, currentBinding, isBound, boundProvider, effectiveForEdit]);

  const testTargetKey = slotTestTargetKey(testTarget);

  useEffect(() => {
    setTestResult(null);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    return () => {
      testRequestGenRef.current += 1;
      const ctrl = testAbortRef.current;
      testAbortRef.current = null;
      ctrl?.abort();
      setTestingTargetKey("");
      releasePreviewAudio();
    };
  }, [testTargetKey, releasePreviewAudio]);

  const ttsDraftKey = `${ttsVoiceDraft}\u0000${ttsSpeedDraft}\u0000${ttsPromptDraft}`;
  const ttsDraftKeyRef = useRef(ttsDraftKey);
  useEffect(() => {
    if (ttsDraftKeyRef.current === ttsDraftKey) return;
    ttsDraftKeyRef.current = ttsDraftKey;
    if (slotId !== "voice_tts") return;
    testRequestGenRef.current += 1;
    const ctrl = testAbortRef.current;
    testAbortRef.current = null;
    ctrl?.abort();
    setTestingTargetKey("");
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestResult(null);
  }, [ttsDraftKey, slotId, releasePreviewAudio]);

  const resetTestState = useCallback(() => {
    setTestResult(null);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
  }, [releasePreviewAudio]);

  const stopSlotTest = useCallback(() => {
    testRequestGenRef.current += 1;
    const ctrl = testAbortRef.current;
    testAbortRef.current = null;
    ctrl?.abort();
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestingTargetKey("");
    setTestResult({ tone: "warn", text: "已停止测试" });
  }, [releasePreviewAudio]);

  const startPreview = useCallback((url) => {
    if (!PREVIEW_AUDIO_DATA_URL.test(url)) {
      setPreviewHint("这段试听地址无法播放");
      setPreviewPlaying(false);
      return;
    }
    releasePreviewAudio();
    setPreviewHint("");
    let audio;
    try {
      audio = new Audio(url);
    } catch {
      setPreviewPlaying(false);
      setPreviewHint("浏览器无法播放这段试听");
      return;
    }
    audioRef.current = audio;
    audio.onended = () => {
      if (audioRef.current !== audio) return;
      audioRef.current = null;
      setPreviewPlaying(false);
    };
    audio.onerror = () => {
      if (audioRef.current !== audio) return;
      audioRef.current = null;
      setPreviewPlaying(false);
      setPreviewHint("试听播放失败，请再点一次");
    };
    setPreviewPlaying(true);
    try {
      const pending = audio.play();
      if (pending && typeof pending.then === "function") {
        pending.then(() => {
          if (audioRef.current !== audio) return;
        }).catch((err) => {
          if (audioRef.current !== audio) return;
          if (err?.name === "AbortError") return;
          audioRef.current = null;
          try {
            audio.pause();
          } catch {
            // 播放被拦截后元素可能已不可用。
          }
          setPreviewPlaying(false);
          setPreviewHint("浏览器拦截了播放，请再点一次试听");
        });
      }
    } catch {
      audioRef.current = null;
      setPreviewPlaying(false);
      setPreviewHint("浏览器无法播放这段试听");
    }
  }, [releasePreviewAudio]);

  const stopPreview = useCallback(() => {
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
  }, [releasePreviewAudio]);

  const handleTestTarget = useCallback(async () => {
    if (isReadonly || !showTestButton || !testTarget || testTarget.untestable || !testTarget.provider) return;
    const target = testTarget;
    const key = testTargetKey;
    const probe = slotSupportsModelProbe(slotId);
    if (!probe && !protocolSupportsHttpTest(target.provider.protocol)) return;
    const prevCtrl = testAbortRef.current;
    const controller = new AbortController();
    testAbortRef.current = controller;
    const gen = ++testRequestGenRef.current;
    setTestingTargetKey(key);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestResult(null);
    prevCtrl?.abort();
    const sameProviderTts = !pendingSelection
      || (isBound && currentBinding.provider_id === pendingSelection.providerId);
    const payload = slotId === "draw_image"
      ? { provider_id: target.provider.id, model_id: target.modelId, for_edit: Boolean(target.forEdit) }
      : slotId === "voice_tts"
        ? {
          provider_id: target.provider.id,
          model_id: target.modelId,
          extras: sameProviderTts
            ? buildVoiceTtsProbeExtras(target.provider, target.modelId, {
              voice: ttsVoiceDraft,
              speed: ttsSpeedDraft,
              prompt: ttsPromptDraft,
            })
            : {},
        }
        : { provider_id: target.provider.id, model_id: target.modelId };
    try {
      const res = probe
        ? await measureModel(slotId, payload, target.provider, "single", controller.signal)
        : await testAiProvider({ provider_id: target.provider.id }, { signal: controller.signal });
      if (gen !== testRequestGenRef.current || controller.signal.aborted) return;
      if (!res.ok || !res.data?.success) {
        setTestResult({ tone: "err", text: aiProviderErrorMessage(res) });
        return;
      }
      const r = res.data.result || {};
      const warning = typeof r.warning === "string" ? r.warning.trim() : "";
      const rawAudio = typeof r.audio_data_url === "string" ? r.audio_data_url : "";
      const audioDataUrl = PREVIEW_AUDIO_DATA_URL.test(rawAudio) ? rawAudio : "";
      const fallback = probe && slotId !== "draw_image" ? "模型可用" : "账号检查通过，未测试具体模型";
      const base = `${r.message || fallback}（${r.elapsed_ms ?? 0} ms）`;
      setTestResult({
        ok: true,
        tone: warning ? "warn" : "ok",
        text: warning ? `${base}· ${warning}` : base,
        ...(audioDataUrl ? { audioDataUrl } : {}),
      });
    } finally {
      if (testAbortRef.current === controller) {
        testAbortRef.current = null;
        setTestingTargetKey((current) => (current === key ? "" : current));
      }
    }
  }, [
    isReadonly,
    showTestButton,
    testTarget,
    testTargetKey,
    slotId,
    releasePreviewAudio,
    pendingSelection,
    isBound,
    currentBinding,
    ttsVoiceDraft,
    ttsSpeedDraft,
    ttsPromptDraft,
  ]);

  return {
    testTarget,
    testTargetKey,
    testingTargetKey,
    testResult,
    setTestResult,
    testAbortRef,
    previewPlaying,
    previewHint,
    startPreview,
    stopPreview,
    handleTestTarget,
    stopSlotTest,
    resetTestState,
  };
}
