import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Cpu, Download, Play, Square, UserRound, Volume2 } from "lucide-react";
import { showAlert } from "../../appDialog.js";
import { openKeyManagerDrawer } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
  MIX_SECTIONS,
  builtinSectionSourceView,
  COLAB_TTS_LOCKED_TEXT,
  formatBytes,
  isAsrHotwordsSupported,
  isAudioCppTtsModel,
  isLlmFastReplySupported,
  isRecommendedLocalModel,
  localModelView,
  localSettingsForm,
  managedCloneActive,
  voiceBindingReady,
  voiceErrorText,
} from "../../voiceState.js";
import { InlineSlotConfigurator } from "../ai/InlineSlotConfigurator.jsx";
import { VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";
import { DashscopeCloneCard } from "./DashscopeCloneCard.jsx";
import { DownloadProgress, EnableStoppedNote, canEnableAfterDownload, downloadAndEnable, waitingEnable } from "./enableAfterDownload.jsx";
import { voiceIdleReason } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";

/** 展开指定语音环节的配置卡片；本地与各家供应商都在卡片第一层的来源列表里。 */
export function focusBuiltinModelGroup(section) {
  focusVoiceGroup(`builtin-model-${section}`, `voice-group-builtin-model-${section}`);
}

export function BuiltinModelGroup({ section, builtin }) {
  const { status, setStatus, busy, refresh } = builtin;
  const view = builtinSectionSourceView(section, status);
  const binding = status.registry_bindings?.[`voice_${section}`];
  const ready = voiceBindingReady(binding);
  const active = view.source === "cloud";
  const colabActive = Boolean(status?.local?.colab?.active) && (section === "llm" || section === "tts");
  const localSettings = localSettingsForm(status?.local?.settings);
  const allLocalModels = useMemo(
    () => (Array.isArray(status?.local?.models) ? status.local.models : []),
    [status?.local?.models],
  );
  const sectionLocalModels = useMemo(() => {
    if (section !== "asr" && section !== "tts") return [];
    return allLocalModels
      .filter((m) => m && m.kind === section && !(section === "tts" && isAudioCppTtsModel(m)))
      .sort((a, b) => Number(Boolean(b.installed)) - Number(Boolean(a.installed)));
  }, [allLocalModels, section]);

  const [slotDraftDirty, setSlotDraftDirty] = useState(false);
  const [actionBusy, setActionBusy] = useState("");
  const [ttsPreviewState, setTtsPreviewState] = useState({ state: "idle", text: "" });
  const audioRef = useRef(null);
  const surfaceVisible = useVoiceSurfaceVisible();

  const handleSlotDraftChange = useCallback((draft) => {
    setSlotDraftDirty(Boolean(draft?.dirty));
  }, []);

  const stopPreviewAudio = useCallback(() => {
    if (audioRef.current) {
      try {
        audioRef.current.pause();
        audioRef.current.src = "";
      } catch {
        // 忽略音频释放异常
      }
      audioRef.current = null;
    }
    setTtsPreviewState((prev) => (prev.state === "playing" ? { state: "idle", text: "" } : prev));
  }, []);

  useEffect(() => {
    if (!surfaceVisible) stopPreviewAudio();
  }, [surfaceVisible, stopPreviewAudio]);

  useEffect(() => () => stopPreviewAudio(), [stopPreviewAudio]);

  const locked = Boolean(busy || actionBusy);

  const switchToCloud = (target) => applyBuiltinSources(builtin, [{ section, source: "cloud", target }]);

  const switchToLocalModel = async (modelId) => {
    const result = await applyBuiltinSources(builtin, [{ section, source: `local:${modelId}` }]);
    const picked = sectionLocalModels.find((m) => m.id === modelId);
    return result.ok
      ? { ok: true, text: `已换成本地模型「${picked?.label || modelId}」 · ${result.text}` }
      : { ok: false, text: `没切换成功：${result.text}` };
  };

  const downloadLocalModel = async (modelId, label) => {
    if (locked) return;
    setActionBusy(`dl-${modelId}`);
    try {
      const next = await voiceApi.localDownload(modelId);
      if (next) setStatus?.(next);
    } catch (err) {
      await showAlert(voiceErrorText(err), { title: `下载 ${label} 失败`, tone: "error" });
    } finally {
      setActionBusy("");
    }
  };

  const previewLocalTts = async (model) => {
    if (ttsPreviewState.state === "playing") {
      stopPreviewAudio();
      return;
    }
    stopPreviewAudio();
    setTtsPreviewState({ state: "loading", text: "正在合成试听…" });
    try {
      const speaker = model.voices ? Number(localSettings.tts_speaker || model.voices.default || 0) : 0;
      const speed = Number(localSettings.tts_speed || 1);
      const res = await voiceApi.localTtsPreview(model.id, speaker, Number.isFinite(speed) ? speed : 1);
      const url = res?.audio_data_url || "";
      if (!url) throw new Error("没有拿到试听音频");
      const audio = new Audio(url);
      audioRef.current = audio;
      audio.onended = () => setTtsPreviewState({ state: "idle", text: "" });
      audio.onerror = () => setTtsPreviewState({ state: "idle", text: "" });
      setTtsPreviewState({ state: "playing", text: `正在试听 ${model.label}` });
      await audio.play();
    } catch (err) {
      setTtsPreviewState({ state: "error", text: `试听失败：${voiceErrorText(err)}` });
    }
  };

  const sectionLabel = MIX_SECTIONS.find((item) => item.key === section)?.label || section;
  const cleanSummary = view.activeText;

  const hotwordsSupported = section === "asr" ? isAsrHotwordsSupported(localSettings, status) : false;
  const hotwordCount = section === "asr"
    ? String(localSettings.custom_hotwords || "").split(/\r?\n/).filter((line) => line.trim()).length
    : 0;
  const fastReplySupported = section === "llm" ? isLlmFastReplySupported(status) : false;
  const managedClone = section === "tts" ? managedCloneActive(status) : null;
  // 本机声音克隆在用时显示的引擎名：受管引擎，或 Qwen3-TTS 克隆模型
  const cloneName = view.localKind === "clone" ? managedClone?.name || view.selectedLocalModel.label : "";
  const activeLocalTtsModel =
    section === "tts"
      ? sectionLocalModels.find((m) => m.id === localSettings.tts_model && m.installed) ||
        sectionLocalModels.find((m) => m.installed) ||
        null
      : null;

  const runtimeOverride = useMemo(() => {
    if (colabActive) {
      return {
        active: true,
        text: section === "llm" ? "当前实际用 Colab 临时接管（qwen3-vl-8b）" : "当前实际用 Colab 临时接管（550W 克隆声）",
        canSwitchToCloud: false,
        lockedReason: "关闭 Colab 接管后才会用到这里选的模型",
      };
    }
    const now = status.running ? "当前实际用" : "当前选的是";
    if (view.source === "managed_index") {
      return {
        active: true,
        text: `${now}本机声音克隆（${cloneName}）`,
        canSwitchToCloud: true,
        impact: "切换后要换回克隆声，需到「本机声音克隆」重新启用",
      };
    }
    if (view.localOn) {
      return {
        active: true,
        text: cloneName ? `${now}本机声音克隆（${cloneName}）` : `${now}本地模型（${view.selectedLocalModel?.label || "未下载"}）`,
        canSwitchToCloud: true,
        impact: status.running ? "切换时内置语音服务可能重启，正在说的话会先播完" : "",
      };
    }
    return null;
  }, [section, colabActive, view.source, view.localOn, view.selectedLocalModel?.label, cloneName, status.running]);

  const renderLocalModels = ({ applySource, busy: applying, stateLabel }) => (
    <div className="voice-stack voice-local-inline-pane" id={`voice-model-local-pane-${section}`}>
      {sectionLocalModels.length > 0 ? (
        <div className="voice-local-pick-list" role="radiogroup" aria-label={`本地${sectionLabel}模型`}>
          {sectionLocalModels.map((model) => {
            const mv = localModelView(model);
            const chosen = Boolean(view.localKind === "model" && localSettings[`${section}_model`] === model.id);
            const usable = Boolean(model.installed && !model.runtime_missing);
            // 合成模型没下载也能点：确认后下载，下完自动启用
            const enableLater = !usable && canEnableAfterDownload(model);
            const waiting = enableLater && waitingEnable(status, section)?.model_id === model.id;
            const canPick = !applying && (usable || (enableLater && !waiting && !locked && !colabActive));
            return (
              <div
                key={model.id}
                className={`voice-local-pick-row${chosen ? " is-selected" : ""}`}
                data-local-model={model.id}
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={chosen}
                  className="voice-local-pick-btn"
                  disabled={!canPick}
                  onClick={() => void (enableLater
                    ? downloadAndEnable({ model, setStatus })
                    : applySource(() => switchToLocalModel(model.id)))}
                >
                  <span className="voice-local-pick-radio" aria-hidden="true">
                    <Check size={10} strokeWidth={3} />
                  </span>
                  <span className="voice-local-pick-tx">
                    <span className="voice-local-pick-name">
                      <b>{model.label}</b>
                      {isRecommendedLocalModel(section, model.id) && (
                        <span className="voice-rec-tag">推荐</span>
                      )}
                      {model.streaming && <span className="ob-pill ob-pill--info voice-tag">边说边识别</span>}
                    </span>
                    {model.note && <small className="voice-muted">{model.note}</small>}
                  </span>
                </button>
                <span className="mono voice-local-pick-size">{formatBytes(model.size)}</span>
                <span className="voice-local-pick-ops">
                  {chosen ? (
                    <span className="voice-inuse-pill">{stateLabel}</span>
                  ) : usable ? (
                    <span className="voice-muted">已安装</span>
                  ) : mv.canCancel ? (
                    <DownloadProgress status={status} model={model} setStatus={setStatus} />
                  ) : (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      disabled={enableLater ? !canPick : locked}
                      onClick={() => void (enableLater
                        ? downloadAndEnable({ model, setStatus })
                        : downloadLocalModel(model.id, model.label))}
                    >
                      <Download size={12} aria-hidden="true" /> {enableLater ? "下载并启用" : "下载"}
                    </button>
                  )}
                </span>
              </div>
            );
          })}
        </div>
      ) : (
        <p className="voice-muted">正在读取本机可下载模型清单，也可在下方「本地模型与磁盘」管理下载。</p>
      )}
      <div className="voice-inline voice-actions">
        <span className="voice-muted">
          {section === "asr"
            ? "本机离线识别，录音不出电脑，无需密钥。"
            : "本机离线合成，断网可用；音色、语速与批量试听可在「本地模型与磁盘」里细调。"}
        </span>
        {section === "tts" && activeLocalTtsModel && (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={ttsPreviewState.state === "loading"}
            onClick={() => void previewLocalTts(activeLocalTtsModel)}
          >
            {ttsPreviewState.state === "playing" ? <Square size={12} aria-hidden="true" /> : <Play size={12} aria-hidden="true" />}
            {ttsPreviewState.state === "playing"
              ? "停止试听"
              : ttsPreviewState.state === "loading"
                ? "合成中…"
                : `试听 ${activeLocalTtsModel.label}`}
          </button>
        )}
        <button
          type="button"
          className="voice-link-btn"
          onClick={() => focusVoiceGroup("local-models", "voice-group-local-models")}
        >
          管理本地模型与磁盘
        </button>
      </div>
      {ttsPreviewState.text && (
        <span className={ttsPreviewState.state === "error" ? "voice-bad" : "voice-muted"} role="status">
          {ttsPreviewState.text}
        </span>
      )}
    </div>
  );

  const renderClone = ({ openAdd, stateLabel }) => (
    <div className="voice-stack voice-companion-box" id="voice-model-clone-pane-tts">
      <div className="voice-inline">
        <Volume2 size={15} className="voice-companion-ico" aria-hidden="true" />
        <span>
          {cloneName
            ? `${stateLabel}：${cloneName}`
            : "可使用 GPT-SoVITS v2ProPlus / v5、IndexTTS 2.5 或 Qwen3-TTS 1.7B 在本机离线复刻人声；自建局域网 GPT-SoVITS 服务也可按地址接入。"}
        </span>
      </div>
      <div className="voice-actions">
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => focusVoiceGroup("managed-clone", "voice-group-managed-clone")}
        >
          前往「本机声音克隆」上传录音与启用
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          onClick={openAdd}
        >
          接入自建 GPT-SoVITS 服务
        </button>
      </div>
    </div>
  );

  const installedLocal = sectionLocalModels.filter((m) => m.installed && !m.runtime_missing);
  const useableLocalId = view.installedLocalModel?.runtime_missing ? "" : view.installedLocalModel?.id;
  const localProblem = view.localKind && !view.localReady ? "未就绪" : "";
  const localSources = [];
  if (section === "asr" || section === "tts") {
    const active = view.localKind === "model";
    localSources.push({
      id: "local",
      name: "本地模型",
      Icon: Cpu,
      sub: [
        (active ? view.selectedLocalModel : useableLocalId && view.installedLocalModel)?.label,
        `已装 ${installedLocal.length} 个`,
        "不联网",
      ].filter(Boolean).join(" · "),
      warn: active && Boolean(localProblem),
      problem: localProblem,
      active,
      disabledReason: section === "tts" && colabActive ? COLAB_TTS_LOCKED_TEXT : "",
      // 还没装本地模型时没有 onUse：点选用直接进下载列表
      onUse: useableLocalId ? () => switchToLocalModel(useableLocalId) : undefined,
      renderDetail: renderLocalModels,
    });
  }
  if (section === "tts") {
    const active = view.localKind === "clone";
    localSources.push({
      id: "clone",
      name: "本机声音克隆",
      Icon: UserRound,
      sub: active ? cloneName : "上传录音后在本机复刻人声",
      warn: active && Boolean(localProblem),
      problem: localProblem && "需重新准备",
      active,
      disabledReason: colabActive ? COLAB_TTS_LOCKED_TEXT : "",
      renderDetail: renderClone,
    });
  }

  return (
    <VoiceGroup
      id={`builtin-model-${section}`}
      title={sectionLabel}
      summary={cleanSummary}
      tone={(active ? ready : view.localReady) ? "ok" : "warn"}
      defaultOpen={section === "llm" && active && !ready}
      persistFold={false}
      dirty={slotDraftDirty}
    >
      {colabActive && (
        <div className="voice-hint voice-hint--ok voice-inline" role="status" id={`voice-colab-override-${section}`}>
          <span>
            {section === "llm"
              ? "Colab T4 临时接管中（qwen3-vl-8b），暂停下方对话模型且不叠加单层备用；关闭接管后立即恢复。"
              : "Colab T4 临时接管中（550W 克隆声），暂停下方语音合成；关闭接管后立即恢复。"}
          </span>
          <button
            type="button"
            className="voice-link-btn"
            onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}
          >
            去关闭接管
          </button>
        </div>
      )}

      {section === "tts" && <EnableStoppedNote status={status} kind="tts" />}
      <div className="voice-inline-slot-wrap">
        <InlineSlotConfigurator
          slotId={`voice_${section}`}
          localSources={localSources}
          onChanged={() => void refresh?.()}
          onOpenKeyManager={() => openKeyManagerDrawer()}
          onDraftChange={handleSlotDraftChange}
          runtimeOverride={runtimeOverride}
          onSwitchToCloud={switchToCloud}
          idleReason={voiceIdleReason(status)}
          externalBusy={locked}
          onBusyChange={(on) => builtin.setBusy(on ? `slot-${section}` : "")}
          runtimeBinding={binding}
          runtimeSync={status.voice_sync}
          boundProviderContent={
            section === "tts" && binding?.binding_mode === "registry_ref" && binding.protocol === "dashscope" ? (
              <DashscopeCloneCard
                key={JSON.stringify([binding.provider_id, binding.model_id])}
                binding={binding}
                builtin={builtin}
              />
            ) : null
          }
        />
      </div>

      {/* 各路伴随项摘要与直达入口 */}
      {section === "asr" && (
        <div className="voice-companion-strip" id="voice-asr-companion">
          <span className="voice-muted">
            {hotwordsSupported
              ? `当前识别模型支持热词（已配 ${hotwordCount} 条） · 同音纠偏${localSettings.asr_homophone_fix !== false ? "已开启" : "已关闭"}`
              : `当前识别模型不支持热词，同音纠偏${localSettings.asr_homophone_fix !== false ? "已开启" : "已关闭"}（仍生效）`}
          </span>
          <button
            type="button"
            className="voice-link-btn"
            onClick={() => focusVoiceGroup("experience", "voice-experience-accuracy")}
          >
            编辑热词与同音纠偏
          </button>
        </div>
      )}

      {section === "llm" && (
        <div className="voice-companion-strip" id="voice-llm-companion">
          <span className="voice-muted">
            {fastReplySupported
              ? `快速回答（免思考）${localSettings.llm_fast_reply !== false ? "已开启" : "已关闭"} · `
              : ""}
            想临时借用免费云端显卡同时接管对话、看图与克隆声？
          </span>
          <button
            type="button"
            className="voice-link-btn"
            onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}
          >
            打开 Colab T4 联动
          </button>
        </div>
      )}
    </VoiceGroup>
  );
}
