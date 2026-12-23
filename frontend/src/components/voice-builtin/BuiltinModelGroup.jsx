import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Cloud, Cpu, Download, KeyRound, Play, Square, UserRound, Volume2, X } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { openKeyManagerDrawer } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
  MIX_SECTIONS,
  builtinSectionSourceView,
  COLAB_TTS_LOCKED_TEXT,
  builtinSourceSwitchPatch,
  formatBytes,
  isAsrHotwordsSupported,
  isAudioCppTtsModel,
  isLlmFastReplySupported,
  isRecommendedLocalModel,
  localModelView,
  localSettingsForm,
  managedCloneActive,
  voiceBindingReady,
  voiceBindingSummary,
  voiceErrorText,
} from "../../voiceState.js";
import { InlineSlotConfigurator } from "../ai/InlineSlotConfigurator.jsx";
import { VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";
import { DashscopeCloneCard } from "./DashscopeCloneCard.jsx";
import { restartEffect } from "./shared.js";

const MODEL_TAB_EVENT = "moss:voice-model-tab";

/** 展开指定语音环节的配置卡片，并切换至目标模式（local / cloud / local_gateway / clone）。 */
export function focusBuiltinModelTab(section, mode = "") {
  if (mode && typeof globalThis.dispatchEvent === "function" && typeof CustomEvent === "function") {
    globalThis.dispatchEvent(new CustomEvent(MODEL_TAB_EVENT, { detail: { section, mode } }));
  }
  focusVoiceGroup(`builtin-model-${section}`, `voice-group-builtin-model-${section}`);
}

export function VoiceBinding({ section, binding }) {
  const summary = voiceBindingSummary(binding);
  const labelPrefix = binding?.protocol === "local_gateway" ? "本机网关" : "云端配置";
  return (
    <div className="voice-hint voice-inline voice-binding-bar" id={`voice-registry-banner-${section}`}>
      <span className="voice-binding-bar-text">
        {labelPrefix} · {summary}
        {binding?.fallback?.model_id ? ` · 备用 ${binding.fallback.model_id}` : ""}
      </span>
      <button
        type="button"
        className="voice-link-btn"
        id={`voice-key-manager-open-${section}`}
        onClick={() => openKeyManagerDrawer()}
      >
        <KeyRound size={12} aria-hidden="true" />
        管理全部密钥
      </button>
    </div>
  );
}

function defaultModeForSection(section, view, binding) {
  if (section === "llm") {
    return binding?.protocol === "local_gateway" ? "local_gateway" : "cloud";
  }
  if (section === "tts") {
    if (view.source === "managed_index") return "clone";
    return view.localOn ? "local" : "cloud";
  }
  if (section === "asr") {
    return view.localOn ? "local" : "cloud";
  }
  return "cloud";
}

function activeModeForSection(section, view, binding) {
  if (section === "llm") {
    if (view.source === "colab") return "";
    if (!voiceBindingReady(binding)) return "";
    return binding?.protocol === "local_gateway" ? "local_gateway" : "cloud";
  }
  if (section === "tts") {
    if (view.source === "colab") return "";
    if (view.source === "managed_index") return "clone";
    if (view.localOn) return "local";
    return voiceBindingReady(binding) ? "cloud" : "";
  }
  if (section === "asr") {
    if (view.localOn) return "local";
    return voiceBindingReady(binding) ? "cloud" : "";
  }
  return "";
}

const SECTION_TABS = {
  asr: [
    { id: "local", label: "本地模型", Icon: Cpu },
    { id: "cloud", label: "云端服务商", Icon: Cloud },
  ],
  llm: [
    { id: "local_gateway", label: "本机网关", Icon: Cpu },
    { id: "cloud", label: "云端服务商", Icon: Cloud },
  ],
  tts: [
    { id: "local", label: "本地模型", Icon: Cpu },
    { id: "cloud", label: "云端与免费服务", Icon: Cloud },
    { id: "clone", label: "本机声音克隆", Icon: UserRound },
  ],
};

export function BuiltinModelGroup({ section, builtin }) {
  const { status, setStatus, setBusy, busy, refresh } = builtin;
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

  const initialMode = defaultModeForSection(section, view, binding);
  const [modeTab, setModeTab] = useState(initialMode);
  const [slotDraftDirty, setSlotDraftDirty] = useState(false);
  const [actionBusy, setActionBusy] = useState("");
  const [actionNote, setActionNote] = useState(null);
  const [ttsPreviewState, setTtsPreviewState] = useState({ state: "idle", text: "" });
  const audioRef = useRef(null);
  const mountedRef = useRef(true);
  const modeTabRef = useRef(modeTab);
  modeTabRef.current = modeTab;
  const slotDraftDirtyRef = useRef(slotDraftDirty);
  slotDraftDirtyRef.current = slotDraftDirty;
  const surfaceVisible = useVoiceSurfaceVisible();

  const handleSlotDraftChange = useCallback((draft) => {
    setSlotDraftDirty(Boolean(draft?.dirty));
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (modeTab !== "cloud" && modeTab !== "local_gateway") {
      setSlotDraftDirty(false);
    }
  }, [modeTab]);

  const requestModeTabSwitch = useCallback((targetMode, { clearActionNote = true } = {}) => {
    if (!targetMode || targetMode === modeTabRef.current) {
      if (clearActionNote) setActionNote(null);
      return;
    }
    if (!slotDraftDirtyRef.current) {
      setModeTab(targetMode);
      if (clearActionNote) setActionNote(null);
      return;
    }
    void (async () => {
      const ok = await showConfirm(
        "有尚未确认的模型切换，切换页签会放弃该选择，确定继续吗？",
        {
          title: "放弃未确认的选择",
          tone: "warning",
          confirmText: "放弃并切换",
          cancelText: "留在这里",
          defaultFocus: "cancel",
        },
      );
      if (!ok || !mountedRef.current) return;
      setSlotDraftDirty(false);
      setModeTab(targetMode);
      if (clearActionNote) setActionNote(null);
    })();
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

  // 响应顶部链路节点 / 快捷方案请求的模式切换
  useEffect(() => {
    const onTabSwitch = (event) => {
      if (event?.detail?.section !== section) return;
      const targetMode = event?.detail?.mode;
      if (targetMode && SECTION_TABS[section]?.some((t) => t.id === targetMode)) {
        requestModeTabSwitch(targetMode, { clearActionNote: false });
      }
    };
    globalThis.addEventListener?.(MODEL_TAB_EVENT, onTabSwitch);
    return () => globalThis.removeEventListener?.(MODEL_TAB_EVENT, onTabSwitch);
  }, [section, requestModeTabSwitch]);

  const tabs = SECTION_TABS[section] || [];
  const inUseTab = activeModeForSection(section, view, binding);
  const locked = Boolean(busy || actionBusy);

  const switchToLocalModel = async (modelId) => {
    if (locked) return;
    if (section === "tts" && colabActive) {
      setActionNote({ ok: false, text: COLAB_TTS_LOCKED_TEXT });
      return;
    }
    const patch = builtinSourceSwitchPatch(status, section, `local:${modelId}`);
    if (!patch) return;
    setActionBusy(`local-${modelId}`);
    setBusy?.(`inline-switch-${section}`);
    setActionNote(null);
    try {
      const next = await voiceApi.localSave(patch);
      if (next) setStatus?.(next);
      const picked = sectionLocalModels.find((m) => m.id === modelId);
      setActionNote({
        ok: true,
        text: `已切换为本地模型「${picked?.label || modelId}」 · ${restartEffect(next)}`,
      });
    } catch (err) {
      setActionNote({ ok: false, text: `切换失败：${voiceErrorText(err)}` });
    } finally {
      setActionBusy("");
      setBusy?.("");
    }
  };

  const switchToCloudRoute = useCallback(async () => {
    if (locked || !ready || (section !== "asr" && section !== "tts")) return;
    setActionBusy("to-cloud");
    setBusy?.(`inline-switch-cloud-${section}`);
    setActionNote(null);
    try {
      const next = await voiceApi.localSave({ [section]: false });
      if (!mountedRef.current) return;
      if (next) setStatus?.(next);
      setActionNote({
        ok: true,
        text: `已切换为云端配置 · ${restartEffect(next)}`,
      });
    } catch (err) {
      if (mountedRef.current) {
        setActionNote({ ok: false, text: `切换失败：${voiceErrorText(err)}` });
      }
    } finally {
      if (mountedRef.current) setActionBusy("");
      setBusy?.("");
    }
  }, [locked, ready, section, setBusy, setStatus]);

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

  const cancelLocalDownload = async (modelId) => {
    setActionBusy(`cancel-${modelId}`);
    try {
      const next = await voiceApi.localCancel(modelId);
      if (next) setStatus?.(next);
    } catch (err) {
      await showAlert(voiceErrorText(err), { title: "取消下载失败", tone: "error" });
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
  const qwenCloneSelected = section === "tts" && localSettings.tts && localSettings.tts_model === "qwen3_tts_1_7b_clone";
  const activeLocalTtsModel =
    section === "tts"
      ? sectionLocalModels.find((m) => m.id === localSettings.tts_model && m.installed) ||
        sectionLocalModels.find((m) => m.installed) ||
        null
      : null;

  const switchingToCloud = actionBusy === "to-cloud" || busy === `inline-switch-cloud-${section}`;
  const cloudSwitchDisabledReason = ready
    ? ""
    : binding?.binding_mode === "registry_ref" && binding.reason
      ? `云端模型暂不可用（${binding.reason}），请先在下方修复后再切换`
      : "请先在下方选好并确认可用的云端模型与密钥";

  const runtimeOverride = useMemo(() => {
    if (section === "llm") {
      return colabActive
        ? { active: true, label: "Colab 临时接管", detail: "qwen3-vl-8b", canSwitchToCloud: false }
        : null;
    }
    if (section === "tts" && colabActive) {
      return { active: true, label: "Colab 临时接管", detail: "550W 克隆声", canSwitchToCloud: false };
    }
    if (section === "tts" && view.source === "managed_index") {
      return {
        active: true,
        label: "本机声音克隆",
        detail: managedClone?.name || "",
        canSwitchToCloud: false,
      };
    }
    if ((section === "asr" || section === "tts") && view.localOn) {
      return {
        active: true,
        label: "本地模型",
        detail: view.selectedLocalModel?.label || "",
        canSwitchToCloud: true,
        switchDisabled: !ready || (locked && !switchingToCloud),
        switchDisabledReason: !ready
          ? cloudSwitchDisabledReason
          : locked && !switchingToCloud
            ? "请等待当前操作完成后再切换"
            : "",
        switching: switchingToCloud,
      };
    }
    return null;
  }, [
    section,
    colabActive,
    view.source,
    view.localOn,
    view.selectedLocalModel?.label,
    managedClone?.name,
    ready,
    locked,
    switchingToCloud,
    cloudSwitchDisabledReason,
  ]);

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

      {/* Neon 分段切换：本地模型 ↔ 云端服务商（大模型为 本机网关 ↔ 云端服务商，合成增设 本机声音克隆） */}
      {tabs.length > 0 && (
        <div className="voice-seg-row">
          <div className="voice-seg-tabs" role="tablist" aria-label={`${sectionLabel}运行方式`}>
            {tabs.map(({ id, label, Icon }) => {
              const selected = modeTab === id;
              const isCurrent = inUseTab === id;
              return (
                <button
                  key={id}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  className={`voice-seg-tab${selected ? " is-active" : ""}`}
                  id={`voice-model-tab-${section}-${id}`}
                  onClick={() => requestModeTabSwitch(id)}
                >
                  <Icon size={13} aria-hidden="true" />
                  <span>{label}</span>
                  {isCurrent && <small>{colabActive ? "已让位" : "在用"}</small>}
                </button>
              );
            })}
          </div>
          {actionNote && (
            <span className={actionNote.ok ? "voice-ok" : "voice-bad"} role={actionNote.ok ? "status" : "alert"}>
              {actionNote.text}
            </span>
          )}
        </div>
      )}

      {/* 1. 本地模型选择列表（语音识别 / 语音合成） */}
      {modeTab === "local" && (section === "asr" || section === "tts") && (
        <div className="voice-stack voice-local-inline-pane" id={`voice-model-local-pane-${section}`}>
          {sectionLocalModels.length > 0 ? (
            <div className="voice-local-pick-list" role="radiogroup" aria-label={`本地${sectionLabel}模型`}>
              {sectionLocalModels.map((model) => {
                const mv = localModelView(model);
                const chosen = Boolean(view.localOn && localSettings[`${section}_model`] === model.id);
                const canPick = Boolean(model.installed && !model.runtime_missing && !locked);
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
                      onClick={() => void switchToLocalModel(model.id)}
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
                        <span className="voice-inuse-pill">正在用</span>
                      ) : model.installed && !model.runtime_missing ? (
                        <span className="voice-muted">已安装</span>
                      ) : mv.canCancel ? (
                        <span className="voice-inline">
                          <span className="voice-muted">{mv.text}</span>
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm"
                            onClick={() => void cancelLocalDownload(model.id)}
                          >
                            <X size={12} aria-hidden="true" /> 取消
                          </button>
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-primary btn-sm"
                          disabled={locked}
                          onClick={() => void downloadLocalModel(model.id, model.label)}
                        >
                          <Download size={12} aria-hidden="true" /> 下载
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
      )}

      {/* 2. 云端服务商 / 本机网关：原地 InlineSlotConfigurator */}
      {(modeTab === "cloud" || modeTab === "local_gateway") && (
        <div className="voice-stack voice-cloud-inline-pane" id={`voice-model-cloud-pane-${section}`}>
          {(section === "asr" || section === "tts") && view.localOn && !colabActive && view.source !== "managed_index" && !ready && (
            <div className="voice-hint voice-inline" role="status">
              <span>
                当前{sectionLabel}正在使用本地模型（{view.selectedLocalModel?.label || "本地模型"}）。在下方选好并保存云端模型后，可一键切为云端使用。
              </span>
            </div>
          )}

          <VoiceBinding section={section} binding={binding} />

          <div className="voice-inline-slot-wrap">
            <InlineSlotConfigurator
              slotId={`voice_${section}`}
              filterLocalGatewayOnly={section === "llm" ? modeTab === "local_gateway" : undefined}
              onChanged={() => void refresh?.()}
              onOpenKeyManager={() => openKeyManagerDrawer()}
              onDraftChange={handleSlotDraftChange}
              runtimeOverride={runtimeOverride}
              onSwitchToCloud={runtimeOverride?.canSwitchToCloud ? switchToCloudRoute : undefined}
            />
          </div>

          {section === "tts" && binding?.binding_mode === "registry_ref" && binding.protocol === "dashscope" && (
            <DashscopeCloneCard
              key={JSON.stringify([binding.provider_id, binding.model_id])}
              binding={binding}
              builtin={builtin}
            />
          )}
        </div>
      )}

      {/* 3. 本机声音克隆快捷入口（语音合成） */}
      {section === "tts" && modeTab === "clone" && (
        <div className="voice-stack voice-companion-box" id="voice-model-clone-pane-tts">
          <div className="voice-inline">
            <Volume2 size={15} className="voice-companion-ico" aria-hidden="true" />
            <span>
              {managedClone
                ? `当前正在使用本机声音克隆：${managedClone.name}${managedClone.ready ? "（已就绪）" : "（需重新准备）"}`
                : qwenCloneSelected
                  ? "当前正在使用本地 Qwen3-TTS 1.7B 声音克隆"
                  : "可使用 GPT-SoVITS v2ProPlus / v5、IndexTTS 2.5 或 Qwen3-TTS 1.7B 在本机离线复刻人声；自建局域网 GPT-SoVITS 服务也可在「云端与免费服务」里按地址接入。"}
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
              onClick={() => setModeTab("cloud")}
            >
              接入自建 GPT-SoVITS 服务
            </button>
          </div>
        </div>
      )}

      {/* 4. 各路伴随项摘要与直达入口 */}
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
