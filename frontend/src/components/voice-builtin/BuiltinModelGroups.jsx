import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  Check,
  Cpu,
  FlaskConical,
  KeyRound,
  MessageSquare,
  Mic,
  SlidersHorizontal,
  Sparkles,
  Square,
  Volume2,
  X,
} from "lucide-react";
import { openKeyManagerDrawer } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import { focusVoiceGroup, setVoiceGroupOpen, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";
import {
  MIX_SECTIONS,
  builtinSectionSourceView,
  builtinSourceSwitchPatch,
  chainTestPipelineView,
  currentComboLatencyView,
  encodeMonoWavDataUrl,
  isLocalJevModel,
  isLocalOneJevModel,
  localSettingsForm,
  pipelineTestOutcome,
  pipelineTestPlan,
  pipelineTestSummary,
  recommendationState,
  voiceErrorText,
} from "../../voiceState.js";
import { focusLocalModel, restartEffect } from "./shared.js";
import { BuiltinModelGroup, focusBuiltinModelTab } from "./BuiltinModelGroup.jsx";
import { BuiltinJevGroup } from "./BuiltinJevGroup.jsx";

const NODE_ICONS = {
  vad: Activity,
  asr: Mic,
  jev: SlidersHorizontal,
  llm: MessageSquare,
  tts: Volume2,
};

function mixBusyLabel(section) {
  switch (section) {
    case "vad":
      return "正在切换判停模型，若小智正在说话会等当前句播完再应用…";
    case "asr":
      return "正在切换语音识别，若小智正在说话会等当前句播完再应用…";
    case "jev":
      return "正在切换 Jev 粗筛…";
    case "llm":
      return "正在切换大模型…";
    case "tts":
      return "正在切换语音合成，当前正在播的句子不受影响…";
    case "recommend":
      return "正在应用推荐配置，若小智正在说话会等当前句播完再应用…";
    default:
      return "正在切换模型…";
  }
}

function mixSourceBadge(key, view) {
  if (view.source === "colab") return { text: "Colab", tone: "info" };
  if (view.source === "managed_index") return { text: view.localReady ? "克隆" : "待准备", tone: view.localReady ? "info" : "warn" };
  if (view.source === "off") return { text: "已关", tone: "off" };
  if (view.localOn) return { text: view.localReady ? "本地" : "待下载", tone: view.localReady ? "ok" : "warn" };
  if (key === "vad") return { text: "内置", tone: "off" };
  return { text: view.cloudConfigured ? "云端" : "未配", tone: view.cloudConfigured ? "accent" : "warn" };
}

/** 内置服务顶部交互式「当前语音链路」节点条 + 原地各环节配置卡片。 */
export function BuiltinModelGroups({ builtin }) {
  const { status, setStatus, busy } = builtin;
  const [selectedNode, setSelectedNode] = useState("");
  const [mixBusy, setMixBusy] = useState("");
  const [mixNote, setMixNote] = useState(null);
  // 测试全部环节 / 连贯试跑：{ running, mode?, results: {key: {ok, skipped, running, detail}}, summary, chainMeta? }
  const [pipeline, setPipeline] = useState(null);
  const [recordingChain, setRecordingChain] = useState(false);
  const [openingMic, setOpeningMic] = useState(false);
  const [moreTestOpen, setMoreTestOpen] = useState(false);
  const [playingSlot, setPlayingSlot] = useState(""); // "" | "input" | "reply"
  const moreTestsRef = useRef(null);
  const moreTestsSummaryRef = useRef(null);
  const chainAudioRef = useRef(null);
  const recSessionRef = useRef(null);
  const micOpeningRef = useRef(false);
  const micEpochRef = useRef(0);
  const mountedRef = useRef(true);
  const forcedMoreTestOpen =
    recordingChain || openingMic || Boolean(pipeline?.running && pipeline?.mode === "chain");

  const stopChainAudio = useCallback(() => {
    if (chainAudioRef.current) {
      try {
        chainAudioRef.current.pause();
        chainAudioRef.current.currentTime = 0;
      } catch {
        // ignore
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
      // ignore
    }
    active.stream?.getTracks?.().forEach((t) => t.stop());
    try {
      void active.ctx?.close?.();
    } catch {
      // ignore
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

  if (!status || status.error) return <p className="voice-muted">{status?.error || "正在读取内置服务状态…"}</p>;
  const views = MIX_SECTIONS.map((item) => ({ ...item, view: builtinSectionSourceView(item.key, status) }));
  const focusConfigGroup = focusVoiceGroup;
  const localSettings = localSettingsForm(status?.local?.settings);

  const openNodeConfig = (key, view) => {
    setSelectedNode((prev) => (key === "vad" && prev === "vad" ? "" : key));
    if (key === "vad") return;
    if (view.source === "colab") {
      focusConfigGroup("local-models", "voice-local-colab-bridge");
      return;
    }
    if (view.source === "managed_index") {
      focusConfigGroup("managed-clone", "voice-group-managed-clone");
      return;
    }
    if (key === "jev") {
      focusConfigGroup("builtin-model-jev", "voice-group-builtin-model-jev");
      return;
    }
    const targetTab =
      key === "llm"
        ? status?.registry_bindings?.voice_llm?.protocol === "local_gateway"
          ? "local_gateway"
          : "cloud"
        : view.localOn
          ? "local"
          : "cloud";
    focusBuiltinModelTab(key, targetTab);
  };

  const toggleChainAudio = async (slot, url) => {
    if (!url) return;
    if (playingSlot === slot && chainAudioRef.current) {
      stopChainAudio();
      return;
    }
    stopChainAudio();
    try {
      const audio = new Audio(url);
      chainAudioRef.current = audio;
      setPlayingSlot(slot);
      audio.onended = () => {
        if (mountedRef.current) setPlayingSlot("");
      };
      audio.onerror = () => {
        if (mountedRef.current) setPlayingSlot("");
      };
      await audio.play();
    } catch {
      if (mountedRef.current) setPlayingSlot("");
    }
  };

  const runPipelineTest = async () => {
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
        plan
          .filter((step) => step.kind !== "static")
          .map(async (step) => {
            let result = null;
            let failure = null;
            try {
              result = await (step.kind === "managed_index"
                ? voiceApi.managedClone({ action: "preview_active" })
                : voiceApi.builtinModelsTest(step.section, step.input));
            } catch (error) {
              failure = error;
            }
            const outcome = pipelineTestOutcome(result, failure, voiceErrorText);
            results[step.key] = outcome;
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

  /** 整链连贯测试：测试录音 → 1.判停 → 2.语音识别（本地也真跑推理） → 3.Jev粗筛 → 4.大模型回复 → 5.语音合成。 */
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
      } catch (error) {
        err = error;
      }
      if (mountedRef.current) {
        setPipeline(chainTestPipelineView(res, err, voiceErrorText));
        if (res?.ok) {
          void builtin.refresh?.();
        }
      }
    } finally {
      builtin.setBusy("");
    }
  };

  /** 电脑麦克风录制最长 3.5 秒真话（再次点击立即结束并送入 5 步连贯测试）。 */
  const toggleRecordChainTest = async () => {
    if (recordingChain && recSessionRef.current) {
      const done = stopMicSession();
      if (done) void done.finish();
      return;
    }
    if (micOpeningRef.current) {
      return;
    }
    if (!globalThis.navigator?.mediaDevices?.getUserMedia) {
      setMoreTestOpen(false);
      setMixNote({ ok: false, text: "当前环境不支持麦克风录音，可直接点击「连贯试跑」使用内置测试语音跑完全链路。" });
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
        try {
          void ctx.close?.();
        } catch {
          // ignore
        }
        return;
      }
      const sampleRate = ctx.sampleRate || 16000;
      const source = ctx.createMediaStreamSource(stream);
      const processor = ctx.createScriptProcessor(4096, 1, 1);
      const chunks = [];
      let finished = false;
      processor.onaudioprocess = (event) => {
        if (finished) return;
        const channel = event.inputBuffer.getChannelData(0);
        chunks.push(new Float32Array(channel));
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
          if (mountedRef.current) {
            setMixNote({ ok: false, text: "录音时间太短，请点击「录真话测」后清晰说一句 1～3 秒的话。" });
          }
          return;
        }
        const merged = new Float32Array(totalLen);
        let offset = 0;
        for (const arr of chunks) {
          merged.set(arr, offset);
          offset += arr.length;
        }
        const wavDataUrl = encodeMonoWavDataUrl(merged, sampleRate);
        await runChainTest({ audio_wav_base64: wavDataUrl });
      };

      sessionObj.finish = finish;
      sessionObj.timer = setTimeout(() => {
        void finish();
      }, 3500);
      recSessionRef.current = sessionObj;
      pendingStream = null;
      pendingCtx = null;
      setRecordingChain(true);
    } catch (error) {
      pendingStream?.getTracks?.().forEach((t) => t.stop());
      try {
        void pendingCtx?.close?.();
      } catch {
        // ignore
      }
      if (micEpochRef.current === myEpoch) {
        stopMicSession();
        if (mountedRef.current) {
          setMixNote({
            ok: false,
            text: `无法打开电脑麦克风（${error?.message || "未授予麦克风权限"}）；可直接点击「连贯试跑」使用内置测试人声测试全链。`,
          });
        }
      }
    } finally {
      if (micEpochRef.current === myEpoch) {
        micOpeningRef.current = false;
        if (mountedRef.current) {
          setOpeningMic(false);
        }
      }
    }
  };

  const handleSelectSource = async (section, label, nextValue) => {
    stopChainAudio();
    stopMicSession(true);
    setPipeline(null);
    const currentView = builtinSectionSourceView(section, status);
    const pickedOption = currentView.options.find((opt) => opt.value === nextValue);
    if (nextValue === "cloud" && !currentView.cloudConfigured) {
      if (section === "jev") {
        focusConfigGroup("builtin-model-jev", "voice-group-builtin-model-jev");
      } else {
        focusBuiltinModelTab(section, "cloud");
      }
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
          text:
            nextValue === "off"
              ? `已关闭 Jev 语音筛选（密钥与模型配置已保留） · ${restartEffect(next)}`
              : payload.jev_model && isLocalJevModel(payload.jev_model)
                ? `已切换为本地决策（${pickedOption?.modelLabel || payload.jev_model} · ${accelLabel} · 免密钥） · ${restartEffect(next)}`
                : `已切换为云端模型（${currentView.cloudModel}） · ${restartEffect(next)}`,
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
      focusConfigGroup("managed-clone", "voice-group-managed-clone");
      return;
    }
    const isCloudOrEnergy = nextValue === "cloud" || nextValue === "energy";
    const cleanLabel = label.replace(/^\d+\.\s*/, "");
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
    const payload = builtinSourceSwitchPatch(status, section, nextValue);
    if (!payload) return;
    setMixBusy(section);
    builtin.setBusy(`mix-switch-${section}`);
    setMixNote(null);
    try {
      const next = await voiceApi.localSave(payload);
      setStatus(next);
      if (!isCloudOrEnergy && section !== "vad") setVoiceGroupOpen(`builtin-model-${section}`, false);
      const nextView = builtinSectionSourceView(section, next);
      setMixNote({
        ok: true,
        text: isCloudOrEnergy
          ? section === "vad"
            ? `已切换为内置能量判停 · ${restartEffect(next)}`
            : `已切换为云端模型（${nextView.cloudModel}） · ${restartEffect(next)}`
          : `已切换为本地${cleanLabel}（${nextView.selectedLocalModel?.label || "本地模型"}）${section === "vad" ? "" : "，云端配置与密钥已保留"} · ${restartEffect(next)}`,
      });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
  };

  const toggleQuickKws = async (checked) => {
    if (busy || mixBusy) return;
    setMixBusy("vad");
    builtin.setBusy("mix-switch-kws");
    setMixNote(null);
    try {
      const next = await voiceApi.localSave({ kws: checked });
      setStatus(next);
      setMixNote({
        ok: true,
        text: `${checked ? "已开启" : "已关闭"}命令词抗噪 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
  };

  const recommendedPlan = () => {
    const patch = {};
    const applied = [];
    const missing = [];
    for (const { key, label, view } of views) {
      const rec = recommendationState(key, view.selectValue);
      if (!rec || rec.neutral || rec.chosen || !rec.value) continue;
      const cleanLabel = label.replace(/^\d+\.\s*/, "");
      const opt = view.options.find((item) => item.value === rec.value);
      if (String(rec.value).startsWith("local:") && opt && !opt.installed) {
        missing.push({ key, label: cleanLabel, opt, rec });
        continue;
      }
      const part = builtinSourceSwitchPatch(status, key, rec.value);
      if (!part) continue;
      Object.assign(patch, part);
      applied.push(`${cleanLabel}：${rec.name}`);
    }
    return { patch, applied, missing };
  };
  const recommendedState = recommendedPlan();
  const hasRecommendation = recommendedState.applied.length > 0 || recommendedState.missing.length > 0;
  const recommendedTitle = [
    ...recommendedState.applied,
    ...recommendedState.missing.map((item) => `${item.label}：${item.rec.name}（需先下载）`),
  ].join("；");
  const applyRecommended = async () => {
    const { patch, applied, missing } = recommendedPlan();
    stopChainAudio();
    stopMicSession(true);
    setPipeline(null);
    const missingText = missing.length
      ? `${missing.map((item) => `${item.label}的 ${item.opt.modelLabel || item.rec.name}`).join("、")}还没下载，已定位到模型表，下载后再点一次「使用推荐配置」。`
      : "";
    const locateMissing = () => {
      if (missing.length) focusLocalModel(missing[0].opt.id, "voice-local-avail-fold");
    };
    if (applied.length === 0) {
      setMixNote({ ok: false, text: missingText || "当前已是推荐配置" });
      locateMissing();
      return;
    }
    setMixBusy("recommend");
    builtin.setBusy("mix-switch-recommend");
    setMixNote(null);
    try {
      const next = await voiceApi.localSave(patch);
      setStatus(next);
      setMixNote({
        ok: !missing.length,
        text: `已改为推荐配置（${applied.join("、")}） · ${restartEffect(next)}${missingText ? `；${missingText}` : ""}`,
      });
    } catch (error) {
      setMixNote({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setMixBusy("");
      builtin.setBusy("");
    }
    locateMissing();
  };

  const comboLatency = currentComboLatencyView(status);
  const showComboLatencyPill = Boolean(
    comboLatency.mixPillText && !(comboLatency.source === "estimate" && pipeline?.chainMeta?.firstAudioText),
  );
  const vadView = views.find((item) => item.key === "vad")?.view || null;
  const colabActive = Boolean(status?.local?.colab?.active);

  return (
    <>
      <div className="voice-mix-bar" id="voice-builtin-mix-bar">
        <div className="voice-mix-head">
          <div className="voice-mix-title-wrap">
            <b>当前语音链路</b>
            <span className="voice-muted">点选节点展开配置，下拉切换立即生效</span>
            {showComboLatencyPill && (
              <span
                className={`ob-pill ob-pill--sm ${comboLatency.source === "real" ? "ob-pill--ok" : "ob-pill--info"}`}
                id="voice-builtin-combo-latency"
                data-source={comboLatency.source}
                title={comboLatency.hintText || undefined}
              >
                {comboLatency.mixPillText}
              </span>
            )}
          </div>
          <div className="voice-mix-actions">
            <button
              type="button"
              className="btn btn-ghost"
              id="voice-builtin-open-keys"
              onClick={() => openKeyManagerDrawer()}
              title="查看、替换或清理全部云端服务商与密钥"
            >
              <KeyRound size={13} aria-hidden="true" /> 管理全部密钥
            </button>
            {hasRecommendation ? (
              <button
                type="button"
                className="btn btn-ghost"
                id="voice-builtin-use-recommended"
                onClick={() => void applyRecommended()}
                disabled={Boolean(busy || mixBusy || pipeline?.running || recordingChain || openingMic)}
                title={`一键改为推荐搭配：${recommendedTitle}`}
              >
                <Check size={13} aria-hidden="true" /> 使用推荐配置
              </button>
            ) : (
              <span className="voice-muted" id="voice-builtin-recommended-ok">
                已是推荐配置
              </span>
            )}
            <button
              type="button"
              className="btn btn-primary"
              id="voice-builtin-test-all"
              onClick={runPipelineTest}
              disabled={Boolean(busy || mixBusy || pipeline?.running || recordingChain || openingMic)}
              title="检查云端绑定与本地模型就绪状态。实际推理请用更多测试里的连贯试跑"
            >
              <FlaskConical size={13} aria-hidden="true" /> {pipeline?.running && pipeline?.mode !== "chain" ? "测试中…" : "测试链路"}
            </button>
            <details
              ref={moreTestsRef}
              className="voice-mix-more-tests"
              id="voice-builtin-more-tests"
              open={moreTestOpen || forcedMoreTestOpen}
              onKeyDown={(e) => {
                if (e.key === "Escape" && moreTestOpen && !forcedMoreTestOpen) {
                  e.preventDefault();
                  e.stopPropagation();
                  setMoreTestOpen(false);
                  moreTestsSummaryRef.current?.focus();
                }
              }}
            >
              <summary
                ref={moreTestsSummaryRef}
                className="btn btn-ghost"
                onClick={(e) => {
                  e.preventDefault();
                  if (!forcedMoreTestOpen) setMoreTestOpen((prev) => !prev);
                }}
              >
                更多测试
              </summary>
              <div className="voice-mix-more-pop">
                <button
                  type="button"
                  className="btn btn-ghost"
                  id="voice-builtin-test-chain"
                  onClick={() => void runChainTest({})}
                  disabled={Boolean(busy || mixBusy || pipeline?.running || recordingChain || openingMic)}
                  title="整链连贯试跑：内置测试录音 → 1.判停 → 2.语音识别（本地模型也真实推理） → 3.Jev粗筛 → 4.大模型回复 → 5.语音合成并可试听"
                >
                  <Sparkles size={13} aria-hidden="true" /> {pipeline?.running && pipeline?.mode === "chain" ? "连贯试跑中…" : "连贯试跑"}
                </button>
                <button
                  type="button"
                  className={`btn ${recordingChain ? "btn-hud-fire" : "btn-ghost"}`}
                  id="voice-builtin-record-chain"
                  onClick={() => void toggleRecordChainTest()}
                  disabled={Boolean((busy && !recordingChain) || mixBusy || pipeline?.running || openingMic)}
                  title="用电脑麦克风录一句真话（最长 3.5 秒，再点立即结束），从 1.判停 到 5.语音合成 真实跑通全链路"
                >
                  {recordingChain ? <Square size={12} aria-hidden="true" /> : <Mic size={13} aria-hidden="true" />}
                  {recordingChain ? "说完点此送测…" : openingMic ? "请求麦克风…" : "录真话测"}
                </button>
              </div>
            </details>
          </div>
        </div>
        {colabActive && (
          <div className="voice-hint voice-hint--ok voice-inline" role="status" id="voice-builtin-mix-colab-hint">
            <span>Colab T4 临时接管中：大模型、看图与克隆合成已让位给云端 T4，关闭接管即刻恢复原配置。</span>
            <button
              type="button"
              className="voice-link-btn"
              onClick={() => focusConfigGroup("local-models", "voice-local-colab-bridge")}
            >
              管理接管
            </button>
          </div>
        )}
        <div className={`voice-mix-grid${pipeline ? " voice-mix-grid--tested" : ""}`}>
          {views.map(({ key, label, hint, view }) => {
            const badge = mixSourceBadge(key, view);
            const NodeIcon = NODE_ICONS[key] || Cpu;
            const isSelected = selectedNode === key;
            return (
              <div
                className={`voice-mix-field${isSelected ? " is-selected" : ""}`}
                key={key}
                id={`voice-builtin-mix-${key}`}
                data-source-tone={badge.tone}
                title={hint || ""}
              >
                <span className="voice-mix-field-head">
                  <button
                    type="button"
                    className="voice-mix-node-btn"
                    aria-pressed={isSelected}
                    onClick={() => openNodeConfig(key, view)}
                  >
                    <span className="voice-mix-field-title">
                      <NodeIcon size={13} className="voice-mix-node-ico" aria-hidden="true" />
                      <b>{label}</b>
                      <span className={`voice-mix-badge voice-mix-badge--${badge.tone}`}>{badge.text}</span>
                    </span>
                  </button>
                  {key !== "vad" && (
                    <button
                      type="button"
                      className="voice-link-btn"
                      id={`voice-builtin-mix-config-${key}`}
                      onClick={() => openNodeConfig(key, view)}
                    >
                      {view.source !== "colab" && view.source !== "off" && !view.localOn && view.cloudConfigured ? "修改" : "去配置"}
                    </button>
                  )}
                </span>
                <select
                  className="text-input"
                  value={view.selectValue}
                  disabled={Boolean(busy || mixBusy || pipeline?.running || recordingChain || openingMic)}
                  onChange={(e) => handleSelectSource(key, label, e.target.value)}
                  id={`voice-builtin-mix-select-${key}`}
                  aria-label={`${label}当前使用模型`}
                >
                  {view.options.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                {pipeline?.results?.[key] && (
                  <span
                    className={`voice-mix-test voice-mix-test--${pipeline.results[key].running ? "running" : pipeline.results[key].skipped ? "skip" : pipeline.results[key].ok ? "ok" : "fail"}`}
                    id={`voice-builtin-test-${key}`}
                    role={pipeline.results[key].ok === false ? "alert" : undefined}
                  >
                    {pipeline.results[key].running
                      ? "测试中…"
                      : `${pipeline.results[key].skipped ? "—" : pipeline.results[key].ok ? "✓" : "✗"} ${pipeline.results[key].detail}`}
                  </span>
                )}
              </div>
            );
          })}
        </div>

        {/* 点选第 1 节点「拾音判停」时原地展开精简判停控制条 */}
        {selectedNode === "vad" && vadView && (
          <div className="voice-mix-vad-panel" id="voice-builtin-mix-vad-panel">
            <div className="voice-mix-vad-head">
              <b>拾音判停与命令词抗噪</b>
              <span className="voice-muted">仅在本机运行，不上传录音</span>
              <button
                type="button"
                className="voice-link-btn"
                onClick={() => focusConfigGroup("local-models", "voice-local-vad-addons")}
              >
                去本地模型管理
              </button>
              <button
                type="button"
                className="voice-link-btn"
                aria-label="收起判停面板"
                onClick={() => setSelectedNode("")}
              >
                <X size={13} aria-hidden="true" />
              </button>
            </div>
            <label className="voice-check">
              <input
                type="checkbox"
                checked={Boolean(localSettings.kws)}
                disabled={Boolean(busy || mixBusy)}
                onChange={(e) => void toggleQuickKws(e.target.checked)}
              />
              <span>启用命令词抗噪（配合本地判停模型，机器轰鸣时仍听清“停止”等短指令）</span>
            </label>
          </div>
        )}

        {pipeline?.summary && (
          <div className={`voice-hint voice-hint--${pipeline.summary.ok ? "ok" : "warn"}`} role="status" id="voice-builtin-test-summary">
            <div>{pipeline.summary.text}</div>
            {pipeline.chainMeta && (
              <div className="voice-chain-meta" id="voice-builtin-chain-meta">
                {pipeline.chainMeta.firstAudioText && (
                  <span
                    className="ob-pill ob-pill--sm ob-pill--info"
                    id="voice-chain-first-audio"
                    title={pipeline.chainMeta.firstAudioHint}
                  >
                    {pipeline.chainMeta.firstAudioText}
                  </span>
                )}
                {pipeline.chainMeta.seedSource && <span>音源：{pipeline.chainMeta.seedSource}</span>}
                {pipeline.chainMeta.recognizedText && (
                  <span>
                    识别：<b>“{pipeline.chainMeta.recognizedText}”</b>
                  </span>
                )}
                {pipeline.chainMeta.replyText && (
                  <span>
                    回复：<b>“{pipeline.chainMeta.replyText}”</b>
                  </span>
                )}
                <span className="voice-chain-btns">
                  {pipeline.chainMeta.inputAudioUrl && (
                    <button
                      type="button"
                      className="btn btn-ghost voice-inline-btn"
                      id="voice-chain-play-input"
                      onClick={() => void toggleChainAudio("input", pipeline.chainMeta.inputAudioUrl)}
                    >
                      {playingSlot === "input" ? <Square size={12} aria-hidden="true" /> : <Volume2 size={13} aria-hidden="true" />}
                      {playingSlot === "input" ? "停止原音" : "听测试原音"}
                    </button>
                  )}
                  {pipeline.chainMeta.replyAudioUrl && (
                    <button
                      type="button"
                      className="btn btn-ghost voice-inline-btn"
                      id="voice-chain-play-reply"
                      onClick={() => void toggleChainAudio("reply", pipeline.chainMeta.replyAudioUrl)}
                    >
                      {playingSlot === "reply" ? <Square size={12} aria-hidden="true" /> : <Volume2 size={13} aria-hidden="true" />}
                      {playingSlot === "reply" ? "停止试听" : "试听合成回复"}
                    </button>
                  )}
                </span>
              </div>
            )}
          </div>
        )}
        {mixBusy && (
          <div className="voice-hint" role="status" aria-live="polite" id="voice-builtin-mix-busy">
            {mixBusyLabel(mixBusy)}
          </div>
        )}
        {mixNote && (
          <div className={`voice-hint voice-hint--${mixNote.ok ? "ok" : "warn"}`} role="status" id="voice-builtin-mix-status">
            {mixNote.text}
          </div>
        )}
      </div>
      <h3 className="voice-section-h">云端与自建服务</h3>
      <BuiltinModelGroup section="asr" builtin={builtin} />
      <BuiltinModelGroup section="llm" builtin={builtin} />
      <BuiltinModelGroup section="tts" builtin={builtin} />
    </>
  );
}

/** Jev 云端配置（高级）：n69 起排在语音识别 / 大模型 / 语音合成 / 视觉理解之后，由语音中心页单独摆放。 */
export function BuiltinJevModelGroup({ builtin }) {
  if (!builtin.status || builtin.status.error) return null;
  return <BuiltinJevGroup builtin={builtin} />;
}
