// 内置语音 5 步对话流程的核心逻辑钩子：来源切换、整链试跑、逐项检查、麦克风试跑与推荐方案。
import { useCallback, useEffect, useRef, useState } from "react";
import { showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { chainSamples, saveTests } from "../../../shared/ai/modelTestHistory.js";
import { focusVoiceGroup, setVoiceGroupOpen, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import {
  MIX_SECTIONS,
  builtinSectionSourceView,
  builtinSourceSwitchPatch,
  chainTestPipelineView,
  displayedCloudTarget,
  encodeMonoWavDataUrl,
  isLocalJevModel,
  isLocalOneJevModel,
  pipelineTestOutcome,
  pipelineTestPlan,
  pipelineTestSummary,
  recommendedModelPlan,
  recommendedPlanTodoText,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { useMenuEscape } from "../../../ui/useMenuEscape.js";
import { downloadAndEnable } from "./enableAfterDownload.jsx";
import { focusLocalModel, restartEffect } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";
import { focusBuiltinModelGroup } from "./BuiltinModelGroup.jsx";

export function useBuiltinPipeline(builtin) {
  const { status, setStatus, busy } = builtin;
  const [selectedNode, setSelectedNode] = useState("");
  const [mixBusy, setMixBusy] = useState("");
  const [mixNote, setMixNote] = useState(null);
  const [pipeline, setPipeline] = useState(null);
  const [recordingChain, setRecordingChain] = useState(false);
  const [openingMic, setOpeningMic] = useState(false);
  const [moreTestOpen, setMoreTestOpen] = useState(false);
  const [playingSlot, setPlayingSlot] = useState("");
  const moreTestsRef = useRef(null);
  const moreTestsSummaryRef = useRef(null);
  const chainAudioRef = useRef(null);
  const recSessionRef = useRef(null);
  const micOpeningRef = useRef(false);
  const micEpochRef = useRef(0);
  const mountedRef = useRef(true);
  const forcedMoreTestOpen = recordingChain || openingMic;
  const latestRef = useRef(null);
  useEffect(() => {
    latestRef.current = { status, busy, mixBusy };
  });

  useMenuEscape(moreTestOpen && !forcedMoreTestOpen, () => {
    setMoreTestOpen(false);
    moreTestsSummaryRef.current?.focus();
  });

  const stopChainAudio = useCallback(() => {
    if (chainAudioRef.current) {
      try {
        chainAudioRef.current.pause();
        chainAudioRef.current.currentTime = 0;
      } catch {
        // 忽略音频释放异常
      }
      chainAudioRef.current = null;
    }
    if (mountedRef.current) setPlayingSlot("");
  }, []);

  const stopMicSession = useCallback((abortPending = false) => {
    if (abortPending) {
      micEpochRef.current += 1;
      micOpeningRef.current = false;
      if (mountedRef.current) setOpeningMic(false);
    }
    const active = recSessionRef.current;
    if (!active) return null;
    recSessionRef.current = null;
    if (abortPending) active.aborted = true;
    clearTimeout(active.timer);
    try {
      active.processor?.disconnect?.();
      active.source?.disconnect?.();
    } catch {
      // 忽略断开异常
    }
    active.stream?.getTracks?.().forEach((t) => t.stop());
    try {
      void active.ctx?.close?.();
    } catch {
      // 忽略关闭异常
    }
    if (mountedRef.current) setRecordingChain(false);
    return active;
  }, []);

  const surfaceVisible = useVoiceSurfaceVisible();

  useEffect(() => {
    if (!surfaceVisible) {
      setMoreTestOpen(false);
      stopChainAudio();
      stopMicSession(true);
    }
  }, [surfaceVisible, stopChainAudio, stopMicSession]);

  useEffect(() => {
    if (!moreTestOpen || forcedMoreTestOpen) return undefined;
    const onDocClick = (event) => {
      if (moreTestsRef.current && !moreTestsRef.current.contains(event.target)) {
        setMoreTestOpen(false);
      }
    };
    document.addEventListener("click", onDocClick);
    return () => document.removeEventListener("click", onDocClick);
  }, [moreTestOpen, forcedMoreTestOpen]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      stopChainAudio();
      stopMicSession(true);
    };
  }, [stopChainAudio, stopMicSession]);

  const closeMoreMenu = () => {
    setMoreTestOpen(false);
    moreTestsSummaryRef.current?.focus();
  };

  const openNodeConfig = (key, view) => {
    setSelectedNode(key);
    if (key === "vad") { focusVoiceGroup("local-models", "voice-local-vad-addons"); return; }
    if (view.source === "colab") { focusVoiceGroup("local-models", "voice-local-colab-bridge"); return; }
    if (view.source === "managed_index") { focusVoiceGroup("managed-clone", "voice-group-managed-clone"); return; }
    if (key === "jev") { focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev"); return; }
    focusBuiltinModelGroup(key);
  };

  const toggleChainAudio = async (slot, url) => {
    if (!url) return;
    if (playingSlot === slot && chainAudioRef.current) { stopChainAudio(); return; }
    stopChainAudio();
    try {
      const audio = new Audio(url);
      chainAudioRef.current = audio;
      setPlayingSlot(slot);
      audio.onended = () => { if (mountedRef.current) setPlayingSlot(""); };
      audio.onerror = () => { if (mountedRef.current) setPlayingSlot(""); };
      await audio.play();
    } catch {
      if (mountedRef.current) setPlayingSlot("");
    }
  };

  const runPipelineTest = async () => {
    setMoreTestOpen(false);
    stopChainAudio();
    const plan = pipelineTestPlan(status);
    const results = Object.fromEntries(
      plan.map((step) => [
        step.key,
        step.kind === "static"
          ? { ok: step.ok, skipped: Boolean(step.skipped), detail: step.detail }
          : { running: true, detail: "测试中…" },
      ]),
    );
    setMixNote(null);
    setPipeline({ running: true, mode: "parallel", results: { ...results }, summary: null, chainMeta: null });
    builtin.setBusy("pipeline-test");
    try {
      await Promise.all(
        plan.filter((step) => step.kind !== "static").map(async (step) => {
          let result = null;
          let failure = null;
          try {
            result = await (step.kind === "managed_index"
              ? voiceApi.managedClone({ action: "preview_active" })
              : voiceApi.builtinModelsTest(step.section, step.input));
          } catch (error) {
            failure = error;
          }
          results[step.key] = pipelineTestOutcome(result, failure, voiceErrorText);
          if (mountedRef.current) {
            setPipeline((prev) => (prev ? { ...prev, results: { ...prev.results, [step.key]: results[step.key] } } : prev));
          }
        }),
      );
      if (mountedRef.current) {
        setPipeline({ running: false, mode: "parallel", results, summary: pipelineTestSummary(results), chainMeta: null });
      }
    } finally {
      builtin.setBusy("");
    }
  };

  const runChainTest = async (payload = {}) => {
    setMoreTestOpen(false);
    stopChainAudio();
    const runningResults = Object.fromEntries(
      MIX_SECTIONS.map(({ key }, idx) => [key, { running: true, detail: `第 ${idx + 1} 棒接力等待中…` }]),
    );
    setMixNote(null);
    setPipeline({ running: true, mode: "chain", results: runningResults, summary: null, chainMeta: null });
    builtin.setBusy("chain-test");
    try {
      let res = null;
      let err = null;
      try {
        res = await voiceApi.builtinModelsTest("chain", payload);
        saveTests(chainSamples(status, res));
      } catch (error) {
        err = error;
      }
      if (mountedRef.current) {
        setPipeline(chainTestPipelineView(res, err, voiceErrorText));
        if (res?.ok) void builtin.refresh?.();
      }
    } finally {
      builtin.setBusy("");
    }
  };

  const toggleRecordChainTest = async () => {
    if (recordingChain && recSessionRef.current) {
      const done = stopMicSession();
      if (done) void done.finish();
      return;
    }
    if (micOpeningRef.current) return;
    if (!globalThis.navigator?.mediaDevices?.getUserMedia) {
      setMoreTestOpen(false);
      setMixNote({ ok: false, text: "当前环境不支持麦克风录音，可直接点「试跑整个流程」，用语音合成念一句测试话跑完 5 步。" });
      return;
    }
    setMoreTestOpen(false);
    stopChainAudio();
    setMixNote(null);
    const myEpoch = ++micEpochRef.current;
    micOpeningRef.current = true;
    setOpeningMic(true);
    let pendingStream = null;
    let pendingCtx = null;
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true },
      });
      pendingStream = stream;
      if (!mountedRef.current || micEpochRef.current !== myEpoch) {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      const AudioCtx = globalThis.AudioContext || globalThis.webkitAudioContext;
      const ctx = new AudioCtx();
      pendingCtx = ctx;
      if (ctx.state === "suspended" && typeof ctx.resume === "function") {
        await ctx.resume();
      }
      if (!mountedRef.current || micEpochRef.current !== myEpoch) {
        stream.getTracks().forEach((t) => t.stop());
        try { void ctx.close?.(); } catch { /* ignore */ }
        return;
      }
      const sampleRate = ctx.sampleRate || 16000;
      const source = ctx.createMediaStreamSource(stream);
      const processor = ctx.createScriptProcessor(4096, 1, 1);
      const chunks = [];
      let finished = false;
      processor.onaudioprocess = (event) => {
        if (finished) return;
        chunks.push(new Float32Array(event.inputBuffer.getChannelData(0)));
      };
      source.connect(processor);
      processor.connect(ctx.destination);

      const sessionObj = { stream, ctx, source, processor, timer: null, finish: null, aborted: false };
      const finish = async () => {
        if (finished || sessionObj.aborted) return;
        finished = true;
        stopMicSession();
        const totalLen = chunks.reduce((sum, arr) => sum + arr.length, 0);
        if (totalLen < sampleRate * 0.25) {
          if (mountedRef.current) setMixNote({ ok: false, text: "录音时间太短，请点「用麦克风试跑」后清晰说一句 1～3 秒的话。" });
          return;
        }
        const merged = new Float32Array(totalLen);
        let offset = 0;
        for (const arr of chunks) { merged.set(arr, offset); offset += arr.length; }
        await runChainTest({ audio_wav_base64: encodeMonoWavDataUrl(merged, sampleRate) });
      };

      sessionObj.finish = finish;
      sessionObj.timer = setTimeout(() => { void finish(); }, 3500);
      recSessionRef.current = sessionObj;
      pendingStream = null;
      pendingCtx = null;
      setRecordingChain(true);
    } catch (error) {
      pendingStream?.getTracks?.().forEach((t) => t.stop());
      try { void pendingCtx?.close?.(); } catch { /* ignore */ }
      if (micEpochRef.current === myEpoch) {
        stopMicSession();
        if (mountedRef.current) {
          setMixNote({
            ok: false,
            text: `无法打开电脑麦克风（${error?.message || "未授予麦克风权限"}）；可直接点「试跑整个流程」，用语音合成念一句测试话跑完 5 步。`,
          });
        }
      }
    } finally {
      if (micEpochRef.current === myEpoch) {
        micOpeningRef.current = false;
        if (mountedRef.current) setOpeningMic(false);
      }
    }
  };

  const noteCloudSwitch = async (section, successText) => {
    const target = displayedCloudTarget(section, status);
    if (!target) {
      setMixNote({ ok: false, text: "没有切换：页面上的服务商和模型对不上，请重新选择" });
      return;
    }
    setMixBusy(section);
    builtin.setBusy(`mix-switch-${section}`);
    setMixNote(null);
    try {
      const result = await applyBuiltinSources(builtin, [{ section, source: "cloud", target }]);
      if (!result.ok) {
        setMixNote({ ok: false, text: result.changed ? result.text : `切换失败：${result.text}` });
        return;
      }
      setMixNote({ ok: true, text: `${successText} · ${result.text}` });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
  };

  const handleSelectSource = async (section, label, nextValue) => {
    stopChainAudio();
    stopMicSession(true);
    setPipeline(null);
    const currentView = builtinSectionSourceView(section, status);
    const pickedOption = currentView.options.find((opt) => opt.value === nextValue);
    if (nextValue === "cloud" && !currentView.cloudConfigured) {
      if (section === "jev") focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev");
      else focusBuiltinModelGroup(section);
      setMixNote({ ok: false, text: "请在下方直接选择云端服务商与模型。" });
      return;
    }
    if (section === "jev") {
      if (nextValue !== "off" && pickedOption && !pickedOption.installed) {
        if (pickedOption.isLocal) {
          focusLocalModel(pickedOption.id, "voice-local-avail-fold");
          setMixNote({
            ok: false,
            text: pickedOption.runtimeMissing
              ? "该模型缺少推理组件。请在已定位的模型行点击「准备推理组件」。"
              : `本地决策模型“${pickedOption.modelLabel || pickedOption.id}”尚未下载。请在已定位的模型行点击「下载」。`,
          });
        }
        return;
      }
      if (nextValue === "cloud") {
        await noteCloudSwitch("jev", `已切换为云端模型（${currentView.cloudModel}）`);
        return;
      }
      const payload = builtinSourceSwitchPatch(status, "jev", nextValue);
      if (!payload) return;
      setMixBusy("jev");
      builtin.setBusy("mix-switch-jev");
      setMixNote(null);
      try {
        const next = await voiceApi.localSave(payload);
        setStatus(next);
        if (nextValue === "off" || (payload.jev_model && isLocalJevModel(payload.jev_model))) {
          setVoiceGroupOpen("builtin-model-jev", false);
        }
        const accelLabel = isLocalOneJevModel(payload.jev_model)
          ? next?.local?.onejev_env?.accelerator_label || "本机硬件加速"
          : next?.local?.laya_env?.accelerator === "mps"
            ? "Apple Metal MPS"
            : next?.local?.laya_env?.cuda_found
              ? "CUDA 显卡加速"
              : "本机离线推理";
        setMixNote({
          ok: true,
          text: nextValue === "off"
            ? `已关闭 Jev 语音筛选（密钥与模型配置已保留） · ${restartEffect(next)}`
            : `已切换为本地决策（${pickedOption?.modelLabel || payload.jev_model} · ${accelLabel} · 免密钥） · ${restartEffect(next)}`,
        });
      } catch (error) {
        setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
      } finally {
        setMixBusy("");
        builtin.setBusy("");
      }
      return;
    }
    if (section === "tts" && nextValue === "local:qwen3_tts_1_7b_clone") {
      focusVoiceGroup("managed-clone", "voice-group-managed-clone");
      return;
    }
    const isCloudOrEnergy = nextValue === "cloud" || nextValue === "energy";
    const cleanLabel = label.replace(/^\d+\.\s*/, "");
    if (section === "tts" && nextValue.startsWith("local:") && pickedOption && !pickedOption.installed) {
      setMixNote(null);
      await downloadAndEnable({ model: status.local.models.find((item) => item.id === pickedOption.id), setStatus });
      return;
    }
    if (!isCloudOrEnergy && pickedOption && !pickedOption.installed) {
      focusLocalModel(pickedOption.id, "voice-local-avail-fold");
      setMixNote({
        ok: false,
        text: pickedOption.runtimeMissing
          ? "该模型缺少推理组件。请在已定位的模型行点击「准备推理组件」。"
          : `本地${cleanLabel}模型“${pickedOption.modelLabel || pickedOption.label}”尚未下载。请在已定位的模型行点击「下载」。`,
      });
      return;
    }
    if (nextValue === "cloud") {
      await noteCloudSwitch(section, `已切换为云端模型（${currentView.cloudModel}）`);
      return;
    }
    const payload = builtinSourceSwitchPatch(status, section, nextValue);
    if (!payload) return;
    setMixBusy(section);
    builtin.setBusy(`mix-switch-${section}`);
    setMixNote(null);
    try {
      const next = await voiceApi.localSave(payload);
      setStatus(next);
      if (nextValue !== "energy" && section !== "vad") setVoiceGroupOpen(`builtin-model-${section}`, false);
      const nextView = builtinSectionSourceView(section, next);
      setMixNote({
        ok: true,
        text: nextValue === "energy"
          ? `已切换为内置能量判停 · ${restartEffect(next)}`
          : `已切换为本地${cleanLabel}（${nextView.selectedLocalModel?.label || "本地模型"}）${section === "vad" ? "" : "，云端配置与密钥已保留"} · ${restartEffect(next)}`,
      });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
  };

  const applyRecommended = async (recommended) => {
    closeMoreMenu();
    let plan = recommended;
    let changed = false;
    while (plan.applied.length > 0) {
      const sectionLines = (title, items, text) => (items.length ? [title, ...items.map((item) => `• ${item.label}：${text(item)}`)] : []);
      const ok = await showConfirm(
        [
          ...(changed ? ["设置刚刚有变化，刚才那份没有写入，下面按最新设置重新列出。"] : []),
          `下面 ${plan.applied.length} 个环节会立即换掉，其他环节不动：`,
          ...plan.applied.map((item) => `• ${item.label}：${item.from} → ${item.to}`),
          ...sectionLines("还没下载，这次不换：", plan.needDownload, (item) => item.name),
          ...sectionLines("缺推理组件，这次不换：", plan.needRuntime, (item) => item.name),
          ...sectionLines("接管中（跳过）：", plan.takenOver, (item) => item.by),
        ].join("\n"),
        { title: "换成推荐模型？", tone: "warning", confirmText: `换掉这 ${plan.applied.length} 个环节` },
      );
      if (!ok || !mountedRef.current) return;
      const latest = latestRef.current;
      if (latest.busy || latest.mixBusy) {
        setMixNote({ ok: false, text: "正在保存其他设置，这次没有换。等它完成后再点一次「换成推荐模型」。" });
        return;
      }
      const fresh = recommendedModelPlan(latest.status);
      if (JSON.stringify(fresh) === JSON.stringify(plan)) break;
      plan = fresh;
      changed = true;
    }
    const { patch, applied } = plan;
    const todo = [...plan.needDownload, ...plan.needRuntime];
    const todoText = recommendedPlanTodoText(plan);
    const locateTodo = () => { if (todo.length) focusLocalModel(todo[0].id, "voice-local-avail-fold"); };
    if (applied.length === 0) {
      setMixNote({
        ok: !todo.length,
        text: [changed ? "设置刚刚有变化，这次没有写入" : "", todoText || "现在没有需要换的环节"].filter(Boolean).join("；"),
      });
      locateTodo();
      return;
    }
    stopChainAudio();
    stopMicSession(true);
    setPipeline(null);
    setMixBusy("recommend");
    builtin.setBusy("mix-switch-recommend");
    setMixNote(null);
    try {
      const next = await voiceApi.localSave(patch);
      setStatus(next);
      setMixNote({
        ok: !todo.length,
        text: `已换成推荐模型（${applied.map((item) => `${item.label}：${item.to}`).join("、")}） · ${restartEffect(next)}${todoText ? `；${todoText}` : ""}`,
      });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
    locateTodo();
  };

  return {
    selectedNode,
    mixBusy,
    mixNote,
    pipeline,
    recordingChain,
    openingMic,
    moreTestOpen,
    setMoreTestOpen,
    forcedMoreTestOpen,
    playingSlot,
    moreTestsRef,
    moreTestsSummaryRef,
    closeMoreMenu,
    openNodeConfig,
    toggleChainAudio,
    runPipelineTest,
    runChainTest,
    toggleRecordChainTest,
    handleSelectSource,
    applyRecommended,
  };
}
