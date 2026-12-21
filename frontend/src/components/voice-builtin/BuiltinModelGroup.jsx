import React, { useEffect, useMemo, useRef, useState } from "react";
import { Square, FlaskConical, Trash2, ChevronDown, RefreshCw, Upload, Volume2, Plus, Check } from "lucide-react";
import { showConfirm } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import { SaveBar, VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "../VoiceLayout.jsx";
import { requestAiRegistryGoto } from "../../aiRegistryFocus.js";
import { requestManagedCloneEngine } from "./ManagedCloneGroup.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import {
  CLOUD_VENDOR_PRESETS,
  DASHSCOPE_MODEL_OPTIONS,
  DOUBAO_MODEL_OPTIONS,
  GPT_SOVITS_MODEL_OPTIONS,
  SECTIONS,
  VOICE_START_NEW_PROFILE_EVENT,
  activeVendorPresetId,
  alibabaOpenaiTtsMismatch,
  applyDefaultTtsVoice,
  applyTtsVoiceChange,
  builtinKeyPlaceholder,
  builtinModelForm,
  builtinModelSummary,
  builtinSectionSourceView,
  canAutoFetchModels,
  canCloneDashscopeModel,
  canSaveSection,
  chatOnlyAudioGatewayError,
  dashscopeClonedVoicesKey,
  dashscopeTtsSpeedNote,
  emptyForm,
  filterModelOptions,
  finalUrl,
  findPeerCloudSource,
  formDirty,
  formatCloudProfileLabel,
  generateProfileId,
  inferDashscopeVoiceTargetModel,
  inferVendorShortName,
  isDashscope,
  isEdge,
  isGptSovits,
  isLoopbackServiceUrl,
  serviceUrlPort,
  isSectionBlank,
  llmBenchmarkHintFor,
  modelsListError,
  modelsListKey,
  ownKeyReusable,
  presetModelOptionsFor,
  providerAdvancedAutoOpen,
  providerCardView,
  savedNoteText,
  sectionProfiles,
  isDoubao,
  sectionFingerprint,
  sectionInputError,
  sectionPayload,
  switchKind,
  tokenPlanEndpointMismatch,
  ttsVoiceOptionsFor,
  voiceErrorText,
} from "../../voiceState.js";
import { restartEffect } from "./shared.js";
import { clearRemoteModelsCacheByUrl, remoteCacheKey, REMOTE_MODELS_CACHE } from "./remoteModelsCache.js";

/** 编辑地址 / 密钥时自动读取模型列表前的停手时间 */
const MODELS_AUTO_FETCH_DEBOUNCE_MS = 1000;
const EMPTY_OPTIONS = [];

/** 内置服务的一项云端模型（大模型 / 语音识别 / 语音合成）：支持拉取全量模型下拉筛选或手填；先测试、后保存；密钥只提交、不回显。 */
function BuiltinModelGroup({ section, builtin }) {
  const { status, setStatus, busy } = builtin;
  const current = SECTIONS.find((item) => item.key === section);
  const entry = status.models?.[section];
  const hasProfilesArray = Array.isArray(entry?.profiles);
  const profiles = sectionProfiles(entry);
  const activeId = entry?.active_id || profiles[0]?.id || "default";
  const [creatingNew, setCreatingNew] = useState(false);
  const [editingId, setEditingId] = useState(activeId);
  const resolvedEditingId =
    !creatingNew && profiles.length > 0 && !profiles.some((p) => p.id === editingId) ? activeId : editingId;
  const selectedProfile = !creatingNew ? profiles.find((p) => p.id === resolvedEditingId) || null : null;
  const effectiveEntry = creatingNew
    ? { configured: false, key_set: false }
    : selectedProfile
      ? { ...selectedProfile, configured: true }
      : entry;
  const baseline = creatingNew
    ? { ...emptyForm(section), profile_id: resolvedEditingId, name: "" }
    : hasProfilesArray
      ? builtinModelForm(section, entry, resolvedEditingId)
      : builtinModelForm(section, entry);
  const [form, setForm] = useState(baseline);
  const formRef = useRef(form);
  formRef.current = form;
  const saveRef = useRef(null);
  const lastPresetSnapshotRef = useRef("");
  const surfaceVisible = useVoiceSurfaceVisible();
  const [test, setTest] = useState(null);
  const [result, setResult] = useState(null);
  const [localBusy, setLocalBusy] = useState("");
  const [remoteModels, setRemoteModels] = useState({ key: "", items: [], modelSections: null, detail: "", ok: null, loading: false });
  const [chosenPresetId, setChosenPresetId] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const [voiceMenuOpen, setVoiceMenuOpen] = useState(false);
  const [playingAudio, setPlayingAudio] = useState(false);
  const [filtering, setFiltering] = useState(false);
  const [showAllModels, setShowAllModels] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [clonedVoices, setClonedVoices] = useState({ key: "", items: [], error: "", loading: false });
  const comboRef = useRef(null);
  const voiceComboRef = useRef(null);
  const cloneFileRef = useRef(null);
  const audioRef = useRef(null);
  const fetchSeq = useRef(0);
  const voicesSeq = useRef(0);
  const testSeq = useRef(0);
  const autoVoicesKeyRef = useRef("");
  const prevActiveIdRef = useRef(activeId);
  const startAddProfileRef = useRef(null);
  const sectionBusyRef = useRef(false);
  const lastGptSovitsEngineRef = useRef("");
  const lastEngineProfileRef = useRef("");
  const engineProfileKey = `${creatingNew ? "new" : "edit"}:${resolvedEditingId}`;
  if (lastEngineProfileRef.current !== engineProfileKey || !isGptSovits(form)) {
    lastEngineProfileRef.current = engineProfileKey;
    lastGptSovitsEngineRef.current = "";
  }
  if (isGptSovits(form)) {
    const trimmedModel = String(form.model || "").trim().toLowerCase();
    if (trimmedModel === "indextts" || trimmedModel === "gpt-sovits") {
      lastGptSovitsEngineRef.current = trimmedModel;
    } else if (!filtering && !lastGptSovitsEngineRef.current) {
      const cleanUrl = String(form.url || "").trim().replace(/\/+$/, "");
      lastGptSovitsEngineRef.current = /:9881(?:\/tts)?$/i.test(cleanUrl) ? "indextts" : "gpt-sovits";
    }
  }
  const dirty = formDirty(baseline, form);
  const saveEnabled = canSaveSection(section, form, test, baseline, selectedProfile);
  const doubao = isDoubao(form);
  const dashscope = isDashscope(form);
  const edge = isEdge(form);
  const gptSovits = isGptSovits(form);
  const indexTts = gptSovits && String(form.model || "").toLowerCase() === "indextts";
  const loopbackHint = section === "tts" && gptSovits && isLoopbackServiceUrl(form.url);
  const [commandCopied, setCommandCopied] = useState(false);
  const directSaveKind = section === "tts" && (edge || gptSovits);
  const presetKind = doubao || dashscope || edge || gptSovits;
  const sourceView = builtinSectionSourceView(section, status);
  const localOn = sourceView.localOn;
  // 本地模型或本机声音克隆正在接管时，云端供应商只是备用，可以「设为当前使用」切回
  const otherSourceOn = localOn || sourceView.source === "managed_index";
  const sectionBusy = Boolean(busy || localBusy);
  sectionBusyRef.current = sectionBusy;
  const cloning = localBusy === "builtin-clone-tts";
  const n = (suffix) => `voice-builtin-${suffix}-${section}`;
  const peerCloud = findPeerCloudSource(section, status, form.url, form.kind || "openai", resolvedEditingId);
  const peerKeySet = Boolean(peerCloud.sameOrigin?.keySet);
  const ownKeySet = ownKeyReusable(effectiveEntry, form, section);
  const currentListKey = modelsListKey(form, effectiveEntry, peerKeySet, section);
  const currentVoicesKey = dashscopeClonedVoicesKey(form, effectiveEntry, peerKeySet);
  const currentCacheKey = remoteCacheKey(section, form, effectiveEntry, peerKeySet);
  const cachedModels = !presetKind ? REMOTE_MODELS_CACHE.get(currentCacheKey) : null;
  const presetOptions = useMemo(
    () => (!presetKind ? presetModelOptionsFor(section, form.url) : EMPTY_OPTIONS),
    [presetKind, section, form.url],
  );
  const liveItems = !presetKind
    ? remoteModels.key === currentListKey && remoteModels.ok !== null
      ? remoteModels.items
      : cachedModels
        ? cachedModels.items
        : null
    : null;
  const usingPresets = !presetKind && (!liveItems || liveItems.length === 0) && presetOptions.length > 0;
  const rawOptions = useMemo(
    () =>
      doubao
        ? DOUBAO_MODEL_OPTIONS[section] || EMPTY_OPTIONS
        : dashscope
          ? DASHSCOPE_MODEL_OPTIONS[section] || EMPTY_OPTIONS
          : gptSovits
            ? GPT_SOVITS_MODEL_OPTIONS[section] || EMPTY_OPTIONS
            : liveItems && liveItems.length > 0
              ? liveItems
              : presetOptions,
    [doubao, dashscope, gptSovits, section, liveItems, presetOptions],
  );
  const modelSections = !presetKind && !usingPresets
    ? remoteModels.key === currentListKey && remoteModels.ok !== null
      ? remoteModels.modelSections
      : cachedModels?.modelSections || null
    : null;
  const filterKind = form.kind || "openai";
  const allOptions = useMemo(
    () => filterModelOptions(rawOptions, "", false, { section, modelSections, kind: filterKind, url: form.url }),
    [rawOptions, section, modelSections, filterKind, form.url],
  );
  const matchedOptions = useMemo(
    () => allOptions.filter((item) => item.sections?.includes(section)),
    [allOptions, section],
  );
  const anyClassified = useMemo(
    () => allOptions.some((item) => item.sections?.length > 0),
    [allOptions],
  );
  const onlyMatched = !presetKind && !showAllModels && anyClassified;
  const scopedOptions = onlyMatched ? matchedOptions : allOptions;
  const filteredOptions = useMemo(
    () => filterModelOptions(rawOptions, form.model, filtering, { section, onlyMatched, modelSections, kind: filterKind, url: form.url }),
    [rawOptions, form.model, filtering, section, onlyMatched, modelSections, filterKind, form.url],
  );
  const baseVoiceOptions = section === "tts" ? ttsVoiceOptionsFor(form) : [];
  const canCloneVoice = section === "tts" && canCloneDashscopeModel(form);
  const clonedVoiceOptions =
    dashscope && canCloneVoice && clonedVoices.key === currentVoicesKey
      ? clonedVoices.items.map((item) => {
          const statusText = String(item.status || "OK").trim();
          const ready = !statusText || /^(?:ok|published|success|succeeded)$/i.test(statusText);
          const targetModel = item.target_model || inferDashscopeVoiceTargetModel(item.voice_id);
          const statusLabel = ready ? "已克隆专属音色" : `克隆处理中（${statusText}，请稍候）`;
          return {
            id: item.voice_id,
            targetModel,
            ready,
            hint: `${statusLabel}${targetModel ? ` · 绑定 ${targetModel}` : ""}`,
          };
        })
      : [];
  const voiceOptions = [...clonedVoiceOptions, ...baseVoiceOptions.filter((opt) => !clonedVoiceOptions.some((c) => c.id === opt.id))];
  const hasDashscopeKey = Boolean(String(form.api_key || "").trim() || ownKeySet || peerKeySet);
  const dashscopeCloneOnly = dashscope && canCloneVoice && baseVoiceOptions.length === 0;
  const hideEmptyVoiceToggle =
    dashscopeCloneOnly &&
    voiceOptions.length === 0 &&
    (!hasDashscopeKey || (clonedVoices.key === currentVoicesKey && !clonedVoices.loading && !clonedVoices.error));
  const gatewayAudioErr = !presetKind ? chatOnlyAudioGatewayError(section, form.url) : "";
  const llmBenchHint = section === "llm" ? llmBenchmarkHintFor(form.model) : "";
  const alibabaTtsHint = section === "tts" ? alibabaOpenaiTtsMismatch(section, form) : null;
  const endpointMismatch = !presetKind && section === "llm" ? tokenPlanEndpointMismatch(form.url, form.api_key) : null;
  const listErr = !presetKind && form.url.trim() ? modelsListError(form, section) : "";
  const inlineListError =
    !presetKind && remoteModels.key === currentListKey && remoteModels.ok === false && remoteModels.detail
      ? remoteModels.detail
      : "";
  // 裸域名只在 /v1 下读到列表：对话不会自动补 /v1，提示一键改用（后端 `suggested_url`）
  const v1Suggestion =
    !presetKind && remoteModels.key === currentListKey && remoteModels.suggestedUrl
      ? remoteModels.suggestedUrl
      : "";

  // n213 ⑤：选了常用厂商预设后首屏只留密钥；有偏离预设的项、出错或没选预设（自定义）时“高级”自动展开
  const view = providerCardView(section, form, chosenPresetId);
  const advancedAutoOpen = providerAdvancedAutoOpen(view, {
    testFailed: Boolean(test && !test.ok),
    hints: Boolean(gatewayAudioErr || endpointMismatch || alibabaTtsHint || v1Suggestion || inlineListError),
    inputError: dirty && !isSectionBlank(form) ? sectionInputError(section, form) : "",
  });

  useEffect(() => {
    if (!menuOpen && !voiceMenuOpen) return undefined;
    const handleOutsideClick = (event) => {
      if (comboRef.current && !comboRef.current.contains(event.target)) {
        setMenuOpen(false);
        setFiltering(false);
      }
      if (voiceComboRef.current && !voiceComboRef.current.contains(event.target)) {
        setVoiceMenuOpen(false);
      }
    };
    // 用 click 而不是 mousedown 关闭：下拉列表占文档流，按下时收起会让下方按钮上移、松开落空导致点击丢失。
    document.addEventListener("click", handleOutsideClick);
    return () => document.removeEventListener("click", handleOutsideClick);
  }, [menuOpen, voiceMenuOpen]);

  useEffect(() => {
    if (prevActiveIdRef.current !== activeId) {
      prevActiveIdRef.current = activeId;
      if (!dirty && !creatingNew) {
        setEditingId(activeId);
        setForm(hasProfilesArray ? builtinModelForm(section, entry, activeId) : builtinModelForm(section, entry));
        setTest(null);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeId]);

  useEffect(() => {
    const onStartNew = (event) => {
      if (event?.detail?.section !== section || sectionBusyRef.current) return;
      void startAddProfileRef.current?.();
    };
    globalThis.addEventListener?.(VOICE_START_NEW_PROFILE_EVENT, onStartNew);
    return () => globalThis.removeEventListener?.(VOICE_START_NEW_PROFILE_EVENT, onStartNew);
  }, [section]);

  useEffect(() => {
    if (!surfaceVisible) {
      if (audioRef.current) {
        audioRef.current.pause();
        audioRef.current = null;
      }
      setPlayingAudio(false);
    }
  }, [surfaceVisible]);

  useEffect(() => {
    return () => {
      if (audioRef.current) {
        audioRef.current.pause();
        audioRef.current = null;
      }
    };
  }, []);

  const update = (key, value) => {
    const cleaned =
      key === "url" && /^(?:https?|wss?):\/\//i.test(value.trim()) && !/[<>]/.test(value)
        ? value.trim().replace(/\s+/g, "").replace(/^(https?|wss?):\/\//i, (m) => m.toLowerCase())
        : value;
    setForm((all) => ({ ...all, [key]: cleaned }));
    setResult(null);
  };

  const stopAudioPreview = () => {
    if (audioRef.current) {
      audioRef.current.pause();
      audioRef.current = null;
    }
    setPlayingAudio(false);
  };

  const toggleAudioPreview = async () => {
    if (!test?.audio_data_url) return;
    if (playingAudio && audioRef.current) {
      stopAudioPreview();
      return;
    }
    stopAudioPreview();
    try {
      const audio = new Audio(test.audio_data_url);
      audioRef.current = audio;
      setPlayingAudio(true);
      audio.onended = () => setPlayingAudio(false);
      audio.onerror = () => setPlayingAudio(false);
      await audio.play();
    } catch {
      setPlayingAudio(false);
    }
  };

  const fetchModels = async ({ auto = false, nextForm = form } = {}) => {
    if (isDoubao(nextForm) || isDashscope(nextForm) || isEdge(nextForm)) return;
    const err = modelsListError(nextForm, section);
    if (err) {
      if (!auto) setRemoteModels({ key: "", items: [], modelSections: null, detail: err, ok: false, loading: false });
      return;
    }
    const nextPeer = findPeerCloudSource(section, status, nextForm.url, nextForm.kind || "openai", resolvedEditingId);
    const nextPeerKeySet = Boolean(nextPeer.sameOrigin?.keySet);
    const reqKey = modelsListKey(nextForm, effectiveEntry, nextPeerKeySet, section);
    const cacheKey = remoteCacheKey(section, nextForm, effectiveEntry, nextPeerKeySet);
    if (auto) {
      if (section === "llm" && tokenPlanEndpointMismatch(nextForm.url, nextForm.api_key)) return;
      if (!canAutoFetchModels(nextForm, effectiveEntry, status, section)) return;
      if (remoteModels.loading && remoteModels.key === reqKey) return;
      if (remoteModels.key === reqKey && remoteModels.ok !== null) return;
      const hit = REMOTE_MODELS_CACHE.get(cacheKey);
      if (hit) {
        setRemoteModels({
          key: reqKey,
          items: hit.items,
          modelSections: hit.modelSections || null,
          suggestedUrl: hit.suggestedUrl || "",
          detail: hit.detail,
          ok: true,
          loading: false,
        });
        return;
      }
    }
    const seq = ++fetchSeq.current;
    setRemoteModels((prev) => ({
      key: reqKey,
      items: prev.key === reqKey ? prev.items : [],
      modelSections: prev.key === reqKey ? prev.modelSections : null,
      detail: "",
      ok: prev.key === reqKey ? prev.ok : null,
      loading: true,
    }));
    try {
      const outcome = await voiceApi.builtinModelsList(section, sectionPayload(section, nextForm));
      if (fetchSeq.current !== seq) return;
      const items = Array.isArray(outcome?.models) ? outcome.models : [];
      const metaSections = outcome?.model_sections && typeof outcome.model_sections === "object" ? outcome.model_sections : null;
      const detail = outcome?.detail || (outcome?.ok ? `已读取 ${items.length} 个模型` : "读取模型列表失败");
      const ok = Boolean(outcome?.ok);
      const suggestedUrl = ok && typeof outcome?.suggested_url === "string" ? outcome.suggested_url : "";
      if (ok && items.length > 0) {
        REMOTE_MODELS_CACHE.set(cacheKey, { items, modelSections: metaSections, detail, suggestedUrl });
      }
      setRemoteModels({
        key: reqKey,
        items,
        modelSections: metaSections,
        suggestedUrl,
        detail,
        ok,
        loading: false,
      });
    } catch (error) {
      if (fetchSeq.current !== seq) return;
      setRemoteModels({
        key: reqKey,
        items: [],
        modelSections: null,
        detail: voiceErrorText(error),
        ok: false,
        loading: false,
      });
    }
  };

  useEffect(() => {
    // 仅在用户当前编辑表单（dirty）且空闲时防抖自动拉取，避免后台隐藏标签或测试/保存中途并发触发 `/models`
    if (!dirty || sectionBusy || presetKind || endpointMismatch || !canAutoFetchModels(form, effectiveEntry, status, section)) return undefined;
    if (remoteModels.key === currentListKey && (remoteModels.loading || remoteModels.ok !== null)) return undefined;
    // 停手 1 秒再读：地址、密钥还没输完时不发请求，免得先报一次鉴权失败
    const timer = setTimeout(() => {
      fetchModels({ auto: true, nextForm: form });
    }, MODELS_AUTO_FETCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dirty, sectionBusy, presetKind, Boolean(endpointMismatch), currentListKey]);

  const applyV1Suggestion = () => {
    if (!v1Suggestion) return;
    const nextForm = { ...form, url: v1Suggestion };
    setForm(nextForm);
    setResult(null);
    setTest(null);
    fetchModels({ auto: true, nextForm });
  };

  const applySuggestedEndpoint = () => {
    if (!endpointMismatch) return;
    const nextForm = { ...form, url: endpointMismatch.suggestedUrl };
    setForm(nextForm);
    setResult(null);
    setTest(null);
    fetchModels({ auto: true, nextForm });
  };

  const applyDashscopeKind = () => {
    setForm((all) => applyDefaultTtsVoice(switchKind("tts", all, "dashscope")));
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setTest(null);
    setResult(null);
  };

  const loadClonedVoices = async (targetForm = form) => {
    if (!isDashscope(targetForm)) return;
    const targetPeer = findPeerCloudSource("tts", status, targetForm.url, "dashscope", resolvedEditingId);
    const targetPeerKeySet = Boolean(targetPeer.sameOrigin?.keySet);
    const targetOwnKeySet = ownKeyReusable(effectiveEntry, targetForm, "tts");
    const hasKey = Boolean(String(targetForm.api_key || "").trim() || targetOwnKeySet || targetPeerKeySet);
    if (!hasKey) return;
    const reqKey = dashscopeClonedVoicesKey(targetForm, effectiveEntry, targetPeerKeySet);
    if (clonedVoices.loading && clonedVoices.key === reqKey) return;
    const seq = ++voicesSeq.current;
    setClonedVoices((prev) => ({
      key: prev.key === reqKey ? reqKey : "",
      items: prev.key === reqKey ? prev.items : [],
      error: "",
      loading: true,
    }));
    try {
      const res = await voiceApi.ttsClonedVoices(sectionPayload("tts", targetForm));
      if (voicesSeq.current !== seq) return;
      if (res?.ok === false) {
        setClonedVoices({
          key: "",
          items: [],
          error: String(res?.detail || "读取已克隆音色失败"),
          loading: false,
        });
        return;
      }
      const items = Array.isArray(res?.voices) ? res.voices : [];
      setClonedVoices({ key: reqKey, items, error: "", loading: false });
    } catch (error) {
      if (voicesSeq.current !== seq) return;
      setClonedVoices({ key: "", items: [], error: voiceErrorText(error), loading: false });
    }
  };

  useEffect(() => {
    if (section !== "tts" || !dashscopeCloneOnly || !hasDashscopeKey || sectionBusy) return undefined;
    if (clonedVoices.key === currentVoicesKey || clonedVoices.loading || autoVoicesKeyRef.current === currentVoicesKey) {
      return undefined;
    }
    const delay = String(form.api_key || "").trim() ? MODELS_AUTO_FETCH_DEBOUNCE_MS : 0;
    const timer = setTimeout(() => {
      autoVoicesKeyRef.current = currentVoicesKey;
      void loadClonedVoices(form);
    }, delay);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section, dashscopeCloneOnly, hasDashscopeKey, sectionBusy, currentVoicesKey, clonedVoices.key, clonedVoices.loading]);

  const handleCloneFilePick = (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    if (file.size > 7 * 1024 * 1024) {
      setTest({
        ok: false,
        detail: "参考录音文件不能超过 7 MB（推荐上传 10～20 秒清晰、无背景音乐的单人说话 WAV / MP3 / M4A）",
        fingerprint: "",
      });
      return;
    }
    const snapshotForm = { ...form };
    stopAudioPreview();
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setResult(null);
    setLocalBusy("builtin-clone-tts");
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const dataUrl = String(reader.result || "");
        const payload = {
          ...sectionPayload("tts", snapshotForm),
          file_name: file.name,
          audio_base64: dataUrl,
        };
        const outcome = await voiceApi.ttsVoiceClone(payload);
        if (outcome?.ok && outcome?.voice_id) {
          const nextForm = {
            ...snapshotForm,
            kind: "dashscope",
            model: outcome.model || snapshotForm.model,
            voice: outcome.voice_id,
          };
          const previewReady = outcome.preview_ok !== false && Boolean(outcome.audio_data_url);
          const fingerprint = previewReady ? sectionFingerprint("tts", nextForm) : "";
          setForm((prev) =>
            isDashscope(prev)
              ? {
                  ...prev,
                  model: outcome.model || prev.model,
                  voice: outcome.voice_id,
                }
              : prev,
          );
          setTest({ ...outcome, ok: previewReady, fingerprint });
          loadClonedVoices(nextForm);
        } else {
          setClonedVoices({ key: "", items: [], error: "", loading: false });
          setTest({
            ok: false,
            detail: outcome?.detail || "声音克隆未通过",
            fingerprint: "",
          });
        }
      } catch (error) {
        setClonedVoices({ key: "", items: [], error: "", loading: false });
        setTest({ ok: false, detail: voiceErrorText(error), fingerprint: "" });
      } finally {
        setLocalBusy("");
      }
    };
    reader.onerror = () => {
      setLocalBusy("");
      setTest({ ok: false, detail: "读取参考录音文件失败", fingerprint: "" });
    };
    reader.readAsDataURL(file);
  };

  const reusePeerSource = (event) => {
    event?.stopPropagation?.();
    if (!peerCloud.reusable) return;
    const nextForm = { ...form, url: peerCloud.reusable.baseUrl };
    setForm(nextForm);
    setResult(null);
    if (!presetKind) {
      setMenuOpen(true);
      setFiltering(false);
      fetchModels({ auto: true, nextForm });
    }
  };

  const pickModel = (modelId) => {
    if (section === "tts") {
      const prevEngine = lastGptSovitsEngineRef.current;
      setForm((all) =>
        applyDefaultTtsVoice(isGptSovits(all) && prevEngine ? { ...all, model: prevEngine } : all, modelId),
      );
      setResult(null);
    } else {
      update("model", modelId);
    }
    setMenuOpen(false);
    setFiltering(false);
    setActiveIndex(-1);
  };

  const handleModelFocus = () => {
    setFiltering(false);
    setActiveIndex(-1);
    if (presetKind || allOptions.length > 0 || Boolean(form.url.trim()) || canAutoFetchModels(form, effectiveEntry, status, section)) {
      setMenuOpen(true);
      if (!endpointMismatch) fetchModels({ auto: true });
    }
  };

  const handleModelChange = (event) => {
    const value = event.target.value;
    if (section === "tts" && isGptSovits(form) && /^(?:indextts|gpt-sovits)$/i.test(value.trim())) {
      const prevEngine = lastGptSovitsEngineRef.current;
      setForm((all) =>
        applyDefaultTtsVoice(isGptSovits(all) && prevEngine ? { ...all, model: prevEngine } : all, value),
      );
      setResult(null);
    } else {
      update("model", value);
    }
    setFiltering(true);
    setActiveIndex(-1);
    if (allOptions.length > 0) setMenuOpen(true);
  };

  const handleModelKeyDown = (event) => {
    if (event.key === "Tab" && menuOpen) {
      setMenuOpen(false);
      setFiltering(false);
      return;
    }
    if (event.key === "Escape" && menuOpen) {
      event.preventDefault();
      event.stopPropagation();
      setMenuOpen(false);
      setFiltering(false);
      return;
    }
    if (event.key === "ArrowDown") {
      if (!menuOpen) {
        setMenuOpen(true);
        setFiltering(false);
        fetchModels({ auto: true });
        return;
      }
      if (filteredOptions.length > 0) {
        event.preventDefault();
        setActiveIndex((idx) => (idx + 1) % filteredOptions.length);
      }
      return;
    }
    if (event.key === "ArrowUp" && menuOpen && filteredOptions.length > 0) {
      event.preventDefault();
      setActiveIndex((idx) => (idx <= 0 ? filteredOptions.length - 1 : idx - 1));
      return;
    }
    if (event.key === "Enter" && menuOpen && activeIndex >= 0 && filteredOptions[activeIndex]) {
      event.preventDefault();
      pickModel(filteredOptions[activeIndex].id);
    }
  };

  const toggleMenu = () => {
    const nextOpen = !menuOpen;
    setMenuOpen(nextOpen);
    setFiltering(false);
    setActiveIndex(-1);
    if (nextOpen && !endpointMismatch) fetchModels({ auto: true });
  };


  const runTest = async () => {
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    stopAudioPreview();
    const inputError = sectionInputError(section, form);
    if (inputError) {
      setTest({ ok: false, detail: inputError, fingerprint: "" });
      if (section === "tts" && isGptSovits(form)) {
        const cleanVoice = String(form.voice || "").trim();
        const isIdx = String(form.model || "").trim().toLowerCase() === "indextts";
        if (!cleanVoice || (!isIdx && cleanVoice.toLowerCase() === "default")) {
          document.getElementById(n("model-voice"))?.focus?.();
        }
      }
      return false;
    }
    const seq = ++testSeq.current;
    const fingerprint = sectionFingerprint(section, form);
    const missingSovitsPrompt =
      section === "tts" &&
      isGptSovits(form) &&
      String(form.model || "").trim().toLowerCase() !== "indextts" &&
      !String(form.prompt_text || "").trim();
    setLocalBusy(`builtin-test-${section}`);
    try {
      const outcome = await voiceApi.builtinModelsTest(section, sectionPayload(section, form));
      if (testSeq.current !== seq) return false;
      let detail = String(outcome?.detail || "");
      if (missingSovitsPrompt && !detail.includes("参考音频原话") && !detail.includes("参考原话")) {
        detail = outcome?.ok
          ? `${detail}（未填参考原话；若对话有吞字跳调，建议补上参考 .wav 对应的原话）`
          : `${detail}（另：尚未填“参考音频原话”，多数 GPT-SoVITS 版本必填参考 .wav 对应的原话，可直接填角色包自带文字）`;
      }
      setTest({ ...outcome, detail, fingerprint });
      return Boolean(outcome?.ok) && sectionFingerprint(section, formRef.current) === fingerprint;
    } catch (error) {
      if (testSeq.current !== seq) return false;
      let detail = voiceErrorText(error);
      if (missingSovitsPrompt && !detail.includes("参考音频原话") && !detail.includes("参考原话")) {
        detail = `${detail}（另：尚未填“参考音频原话”，多数 GPT-SoVITS 版本必填参考 .wav 对应的原话，可直接填角色包自带文字）`;
      }
      setTest({ ok: false, detail, fingerprint: "" });
      return false;
    } finally {
      if (testSeq.current === seq) setLocalBusy("");
    }
  };

  const cancelInflightFetch = () => {
    fetchSeq.current += 1;
    voicesSeq.current += 1;
    testSeq.current += 1;
    setRemoteModels((prev) => (prev.loading ? { ...prev, loading: false } : prev));
    setClonedVoices((prev) => (prev.loading ? { ...prev, loading: false } : prev));
  };

  const presetsDisabledAtLimit = !creatingNew && Boolean(selectedProfile) && profiles.length >= 16;

  const confirmDiscard = () =>
    showConfirm("有未保存的改动，切换后会丢弃，继续吗？", {
      title: "丢弃未保存的改动？",
      tone: "warning",
      confirmText: "继续",
    });

  const selectSavedProfile = async (prof) => {
    if (!creatingNew && prof.id === resolvedEditingId) return;
    if (dirty && !(await confirmDiscard())) return;
    cancelInflightFetch();
    stopAudioPreview();
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(prof.id);
    setForm(builtinModelForm(section, entry, prof.id));
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setTest(null);
    setResult(null);
  };

  const startAddProfile = async () => {
    if (profiles.length >= 16) return;
    if (dirty && !(await confirmDiscard())) return;
    cancelInflightFetch();
    stopAudioPreview();
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const nextId = profiles.length === 0 ? "default" : generateProfileId(section);
    setCreatingNew(profiles.length > 0);
    setEditingId(nextId);
    setForm({ ...emptyForm(section), profile_id: nextId, name: "" });
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setTest(null);
    setResult(null);
  };
  startAddProfileRef.current = startAddProfile;

  const cancelNewProfile = () => {
    cancelInflightFetch();
    stopAudioPreview();
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(activeId);
    setForm(hasProfilesArray ? builtinModelForm(section, entry, activeId) : builtinModelForm(section, entry));
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setTest(null);
    setResult(null);
  };

  const gptSovitsStartCommand = `python api_v2.py -a 127.0.0.1 -p ${serviceUrlPort(form.url) || "9880"}`;
  const copyStartCommand = async () => {
    try {
      await navigator.clipboard.writeText(gptSovitsStartCommand);
      setCommandCopied(true);
      setTimeout(() => setCommandCopied(false), 1500);
    } catch {
      // 剪贴板不可用时用户仍可手动选中命令复制。
    }
  };
  // 自建卡片选的是哪个引擎，就让本机声音克隆预选哪个（其他自建服务不指定）
  const managedEngine = indexTts ? "index_tts" : gptSovits ? "gpt_sovits" : "";
  const gotoManagedClone = (engine) => {
    if (engine) requestManagedCloneEngine(engine);
    focusVoiceGroup("managed-clone", "voice-group-managed-clone");
  };

  const applyVendorPreset = async (preset) => {
    if (presetsDisabledAtLimit) return;
    const untouchedPreset =
      Boolean(lastPresetSnapshotRef.current) && JSON.stringify(form) === lastPresetSnapshotRef.current;
    if (dirty && !untouchedPreset && !(await confirmDiscard())) return;
    cancelInflightFetch();
    stopAudioPreview();
    let targetPid = resolvedEditingId || "default";
    if (!creatingNew && selectedProfile) {
      targetPid = generateProfileId(section);
      setCreatingNew(true);
      setEditingId(targetPid);
    }
    const isCustom = preset.id === "custom";
    let nextForm = {
      ...emptyForm(section),
      profile_id: targetPid,
      name: isCustom ? "" : preset.name || "",
    };
    if (
      preset.kind === "doubao" ||
      preset.kind === "dashscope" ||
      preset.kind === "edge" ||
      preset.kind === "gpt_sovits"
    ) {
      nextForm = switchKind(section, nextForm, preset.kind);
      if (preset.url) nextForm.url = preset.url;
      if (preset.model) nextForm.model = preset.model;
      if (section === "tts") {
        nextForm = applyDefaultTtsVoice(nextForm, nextForm.model);
        if (preset.voice !== undefined) nextForm.voice = preset.voice;
        if (preset.prompt_text !== undefined) nextForm.prompt_text = preset.prompt_text;
      }
    } else {
      nextForm.url = isCustom ? "" : preset.url || "";
      nextForm.model = preset.model || "";
      if (section === "tts") {
        nextForm = applyDefaultTtsVoice(nextForm, nextForm.model);
        if (preset.voice) nextForm.voice = preset.voice;
      }
    }
    lastPresetSnapshotRef.current = JSON.stringify(nextForm);
    setChosenPresetId(preset.id);
    setForm(nextForm);
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    setFiltering(false);
    setTest(null);
    setResult(null);
    if (!isDoubao(nextForm) && !isDashscope(nextForm) && !isEdge(nextForm) && !isGptSovits(nextForm) && nextForm.url) {
      void fetchModels({ auto: true, nextForm });
    }
  };

  /** 设为当前使用：写 `*_active_profile`（语音识别 / 合成同时关掉本地模型），返回最新状态。 */
  const switchToProfile = async (profileId) => {
    const patch =
      section === "llm"
        ? { llm_active_profile: profileId }
        : { [section]: false, [`${section}_active_profile`]: profileId };
    const next = await voiceApi.localSave(patch);
    setStatus(next);
    return next;
  };

  const activateCurrentProfile = async () => {
    if (!selectedProfile) return;
    setLocalBusy(`builtin-activate-${section}`);
    setResult(null);
    try {
      const next = await switchToProfile(selectedProfile.id);
      setResult({
        ok: true,
        text: `已切换当前使用「${formatCloudProfileLabel(selectedProfile, section)}」 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setResult({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setLocalBusy("");
    }
  };

  /** `activate`：保存后顺手设为当前使用（只有「测试并使用」这个明确的按钮会传，普通保存仍只存不切换，n211）。 */
  const save = async ({ activate = false } = {}) => {
    const savedFromListKey = currentListKey;
    const savedFromVoicesKey = currentVoicesKey;
    cancelInflightFetch();
    setMenuOpen(false);
    setVoiceMenuOpen(false);
    stopAudioPreview();
    setLocalBusy(`builtin-save-${section}`);
    try {
      const targetPid = form.profile_id || resolvedEditingId || "default";
      // 保存只存不切换（2026-12-04 用户决定，n211）：仅首个供应商由后端自动设为当前，切换一律走「设为当前使用」或顶部下拉
      const shouldActivate = profiles.length === 0;
      const submitForm =
        hasProfilesArray || creatingNew || form.profile_id
          ? {
              ...form,
              profile_id: targetPid,
              ...(shouldActivate ? { active_profile: targetPid } : {}),
            }
          : {
              ...form,
              ...(shouldActivate ? { active_profile: "default" } : {}),
            };
      const submittedKey = String(form.api_key || "").trim();
      const next = await voiceApi.builtinModelsSave({ [section]: sectionPayload(section, submitForm) });
      const nextEntry = next.models?.[section];
      const nextHasProfiles = Array.isArray(nextEntry?.profiles);
      const savedPid = submitForm.profile_id || nextEntry?.active_id || "default";
      lastPresetSnapshotRef.current = "";
      setChosenPresetId("");
      setCreatingNew(false);
      setEditingId(savedPid);
      prevActiveIdRef.current = nextEntry?.active_id || activeId;
      const nextForm = nextHasProfiles ? builtinModelForm(section, nextEntry, savedPid) : builtinModelForm(section, nextEntry);
      if (submittedKey) {
        clearRemoteModelsCacheByUrl(form.url);
        if (nextForm.url && nextForm.url !== form.url) {
          clearRemoteModelsCacheByUrl(nextForm.url);
        }
      }
      setStatus(next);
      setForm(nextForm);
      const savedProfileObj = nextHasProfiles ? nextEntry.profiles.find((p) => p.id === savedPid) || null : null;
      const nextEffective = savedProfileObj ? { ...savedProfileObj, configured: true } : nextEntry;
      const nextPeer = findPeerCloudSource(section, next, nextForm.url, nextForm.kind || "openai", savedPid);
      const nextPeerKeySet = Boolean(nextPeer.sameOrigin?.keySet);
      const nextListKey = modelsListKey(nextForm, nextEffective, nextPeerKeySet, section);
      const nextCacheKey = remoteCacheKey(section, nextForm, nextEffective, nextPeerKeySet);
      fetchSeq.current += 1;
      voicesSeq.current += 1;
      if (!isDashscope(nextForm)) {
        setClonedVoices({ key: "", items: [], error: "", loading: false });
      } else {
        const nextVoicesKey = dashscopeClonedVoicesKey(nextForm, nextEffective, nextPeerKeySet);
        setClonedVoices((prev) =>
          prev.key === savedFromVoicesKey
            ? { key: nextVoicesKey, items: prev.items, error: "", loading: false }
            : { key: "", items: [], error: "", loading: false },
        );
      }
      setRemoteModels((prev) => {
        if (prev.key === savedFromListKey && prev.items.length > 0) {
          REMOTE_MODELS_CACHE.set(nextCacheKey, {
            items: prev.items,
            modelSections: prev.modelSections || null,
            suggestedUrl: prev.suggestedUrl || "",
            detail: prev.detail,
          });
          return { ...prev, key: nextListKey, loading: false };
        }
        return prev.key === savedFromListKey
          ? { ...prev, key: nextListKey, loading: false }
          : { key: "", items: [], modelSections: null, suggestedUrl: "", detail: "", ok: null, loading: false };
      });
      setTest(null);
      const hasSavedKey = Boolean(savedProfileObj ? savedProfileObj.key_set : nextEntry?.key_set);
      const nextSource = builtinSectionSourceView(section, next);
      const keptAsBackup =
        nextHasProfiles && (savedPid !== (nextEntry?.active_id || "default") || nextSource.source !== "cloud");
      const effect = hasSavedKey ? `密钥存本机、不显示 · ${restartEffect(next)}` : restartEffect(next);
      if (activate && keptAsBackup) {
        // 测试已通过且已保存：把它设为当前使用（后端自动设为当前的首个供应商不会走到这里）
        try {
          const switched = await switchToProfile(savedPid);
          setResult({
            ok: true,
            text: savedNoteText(
              `${current.label}设置`,
              `已设为当前使用 · ${hasSavedKey ? "密钥存本机、不显示 · " : ""}${restartEffect(switched)}`,
            ),
          });
        } catch (error) {
          setResult({
            ok: false,
            text: `已保存，但设为当前使用失败：${voiceErrorText(error)}（可点「设为当前使用」重试）`,
          });
        }
        return;
      }
      setResult({
        ok: true,
        text: savedNoteText(
          `${current.label}设置`,
          keptAsBackup ? `当前使用不变，要用它点「设为当前使用」 · ${effect}` : effect,
        ),
      });
    } catch (error) {
      setResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      setLocalBusy("");
    }
  };

  saveRef.current = save;

  // n213 ⑤：「测试并使用」= 测试 → 保存 → 设为当前使用；测试没过不保存、不切换
  const runTestAndUse = async () => {
    const snapshot = JSON.stringify(form);
    const ok = await runTest();
    if (ok && JSON.stringify(formRef.current) === snapshot) {
      await saveRef.current?.({ activate: true });
    }
  };

  const clear = async () => {
    const deletingSingleFromMany = Boolean(selectedProfile && profiles.length > 1);
    const labelName = selectedProfile ? formatCloudProfileLabel(selectedProfile, section) : current.label;
    const message = deletingSingleFromMany
      ? `删除已保存的供应商“${labelName}”及其本机密钥？其余 ${profiles.length - 1} 套云端配置会保留。`
      : `删除内置服务的“${current.label}”设置与已保存的密钥？删除后内置服务回到回声测试模式。`;
    if (!(await showConfirm(message, { title: "删除设置？", tone: "warning", danger: true, confirmText: "删除" }))) return;
    cancelInflightFetch();
    setMenuOpen(false);
    setLocalBusy(`builtin-clear-${section}`);
    try {
      const next = deletingSingleFromMany
        ? await voiceApi.builtinModelsSave({ [section]: { delete_profile_id: selectedProfile.id } })
        : await voiceApi.builtinModelsSave({}, [section]);
      fetchSeq.current += 1;
      REMOTE_MODELS_CACHE.delete(currentCacheKey);
      clearRemoteModelsCacheByUrl(form.url);
      if (selectedProfile?.url) clearRemoteModelsCacheByUrl(selectedProfile.url);
      if (entry?.url) clearRemoteModelsCacheByUrl(entry.url);
      const nextEntry = next.models?.[section];
      const nextPid = nextEntry?.active_id || "default";
      lastPresetSnapshotRef.current = "";
      setChosenPresetId("");
      setCreatingNew(false);
      setEditingId(nextPid);
      prevActiveIdRef.current = nextPid;
      setStatus(next);
      setForm(
        Array.isArray(nextEntry?.profiles)
          ? builtinModelForm(section, nextEntry, nextPid)
          : builtinModelForm(section, nextEntry),
      );
      setRemoteModels({ key: "", items: [], modelSections: null, suggestedUrl: "", detail: "", ok: null, loading: false });
      setClonedVoices({ key: "", items: [], error: "", loading: false });
      setTest(null);
      setResult({
        ok: true,
        text: deletingSingleFromMany
          ? `已删除供应商“${labelName}” · ${restartEffect(next)}`
          : `已删除${current.label}设置与密钥 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setResult({ ok: false, text: `删除失败：${voiceErrorText(error)}` });
    } finally {
      setLocalBusy("");
    }
  };

  const cloneField = canCloneVoice && (
    <div className="voice-field voice-wide">
      <input
        ref={cloneFileRef}
        type="file"
        accept=".wav,.mp3,.m4a,audio/wav,audio/mpeg,audio/mp4"
        hidden
        onChange={handleCloneFilePick}
        id={n("voice-clone-input")}
      />
      <button
        type="button"
        className="voice-link-btn"
        disabled={sectionBusy}
        onClick={() => cloneFileRef.current?.click()}
        title="选择一段 5～20 秒清晰无伴奏的单人说话录音（WAV / MP3 / M4A，自有或获授权音频），自动克隆并生成专属音色 ID"
        id={n("voice-clone-btn")}
      >
        <Upload size={11} className={localBusy === "builtin-clone-tts" ? "voice-spin" : ""} />
        {localBusy === "builtin-clone-tts" ? "正在克隆音色…" : "上传录音克隆音色"}
      </button>
      {dashscope && (
        <small className="voice-muted" id={n("voice-clone-note")}>
          这里克隆的是阿里百炼账号下的云端音色，与「本机声音克隆」的参考录音、Colab 参考音频各自独立。
        </small>
      )}
    </div>
  );
  const nameField = (hasProfilesArray || creatingNew || Boolean(form.name)) && (
    <label className="voice-wide">
      <span>备注名称（可选，留空按「{inferVendorShortName(form.kind, form.url) || "服务商"} · 模型」显示在顶部下拉框）</span>
      <input
        className="text-input"
        disabled={cloning}
        value={form.name || ""}
        placeholder={`如：主力 ${inferVendorShortName(form.kind, form.url) || current.label}`}
        onChange={(e) => update("name", e.target.value)}
        autoComplete="off"
        id={n("profile-label")}
      />
    </label>
  );
  const kindField = section !== "llm" && (
    <label className="voice-wide">
      <span>接口类型</span>
      <select
        className="text-input"
        disabled={cloning}
        value={
          doubao
            ? "doubao"
            : dashscope
              ? "dashscope"
              : edge
                ? "edge"
                : gptSovits
                  ? "gpt_sovits"
                  : "openai"
        }
        onChange={(e) => {
          setForm((all) => {
            const switched = switchKind(section, all, e.target.value);
            return section === "tts" ? applyDefaultTtsVoice(switched, switched.model) : switched;
          });
          setMenuOpen(false);
          setVoiceMenuOpen(false);
          setFiltering(false);
          setTest(null);
          setResult(null);
        }}
        id={n("model-kind")}
      >
        <option value="openai">OpenAI 兼容（整段{section === "asr" ? "识别" : "合成"}）</option>
        <option value="doubao">豆包流式（{section === "asr" ? "边说边识别" : "边合成边播放"}，首句更快）</option>
        {section === "tts" && (
          <>
            <option value="dashscope">千问 / 百炼（流式合成 · 支持声音克隆）</option>
            <option value="gpt_sovits">GPT-SoVITS / IndexTTS（自建流式克隆）</option>
            <option value="edge">微软 Edge（免费 · 非官方接口，可能随时失效）</option>
          </>
        )}
      </select>
    </label>
  );
  const urlField = !edge && (
    <div className="voice-field voice-wide">
      <div className="voice-field-head">
        <label htmlFor={n("model-url")}>
          地址（
          {doubao
            ? "豆包 WebSocket 地址，一般不用改"
            : dashscope
              ? "千问或百炼地址，填根域名或大模型地址会自动转换"
              : gptSovits
                ? "自建服务地址，如 http://<局域网IP>:9880（自动补 /tts）"
                : current.hint}
          ）
        </label>
        {!doubao && peerCloud.reusable && (
          <button
            type="button"
            className="voice-link-btn"
            disabled={sectionBusy}
            onClick={reusePeerSource}
            id={n("reuse-peer")}
          >
            复用{peerCloud.reusable.label}地址{peerCloud.reusable.keySet ? "与密钥" : ""}
          </button>
        )}
      </div>
      <input
        className="text-input mono"
        disabled={cloning}
        value={form.url}
        onChange={(e) => update("url", e.target.value)}
        spellCheck="false"
        autoComplete="off"
        id={n("model-url")}
      />
    </div>
  );
  const keyField = !edge && (
    <label>
      <span>{doubao || dashscope ? "API Key" : gptSovits ? "密钥（可选）" : "密钥"}</span>
      <input
        className="text-input"
        type="password"
        disabled={cloning}
        value={form.api_key}
        placeholder={
          doubao && !ownKeySet
            ? "控制台 API Key；旧版控制台填“APP ID:Access Token”"
            : dashscope && !ownKeySet && !peerKeySet
              ? "千问 / 百炼按量付费 API Key（sk- 开头）"
              : gptSovits && !ownKeySet
                ? "局域网免密留空；服务端设了 --api-key 时填写"
                : builtinKeyPlaceholder(effectiveEntry, peerCloud.sameOrigin, form, section)
        }
        onChange={(e) => update("api_key", e.target.value)}
        autoComplete="new-password"
        spellCheck="false"
        id={n("model-key")}
      />
    </label>
  );
  const modelField = !edge && (
    <div
      className="voice-field"
      ref={comboRef}
      onBlur={(e) => {
        if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) {
          setMenuOpen(false);
          setFiltering(false);
        }
      }}
    >
      <div className="voice-field-head">
        <label htmlFor={n("model-name")}>
          {doubao ? "资源 ID（留空用默认）" : gptSovits ? "克隆引擎" : "模型"}
        </label>
        {!presetKind && (
          <button
            type="button"
            className="voice-link-btn"
            disabled={remoteModels.loading || sectionBusy}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              setMenuOpen(true);
              setFiltering(false);
              fetchModels({ auto: false });
            }}
            id={n("model-fetch")}
          >
            <RefreshCw size={11} className={remoteModels.loading ? "voice-spin" : ""} />
            {remoteModels.loading
              ? "读取中…"
              : allOptions.length > 0 && !usingPresets
                ? `刷新列表（${onlyMatched && matchedOptions.length < allOptions.length ? `${matchedOptions.length}/${allOptions.length}` : allOptions.length}）`
                : usingPresets
                  ? "读取全量模型"
                  : "读取模型"}
          </button>
        )}
      </div>
      <div className="voice-combo-wrap">
        <input
          className="text-input mono voice-combo-input"
          disabled={cloning}
          value={form.model}
          placeholder={
            doubao
              ? "下拉选择或手动填写资源 ID"
              : dashscope
                ? "下拉选择或手动填写千问 / 百炼语音模型"
                : gptSovits
                  ? "选 gpt-sovits 或 indextts"
                  : usingPresets
                  ? `已预置 ${allOptions.length} 个常用模型，点击选择或填密钥读取全量`
                  : allOptions.length > 0
                    ? onlyMatched && matchedOptions.length < allOptions.length
                      ? `已筛出 ${matchedOptions.length} 个${current.label}模型（共 ${allOptions.length} 个），点击选择或输入查询`
                      : `已读 ${allOptions.length} 个，输入关键词查询或下拉选择`
                    : "输入关键词筛选，或填好地址密钥读取"
          }
          onFocus={handleModelFocus}
          onChange={handleModelChange}
          onKeyDown={handleModelKeyDown}
          spellCheck="false"
          autoComplete="off"
          id={n("model-name")}
        />
        <button
          type="button"
          className="voice-combo-toggle"
          disabled={cloning}
          aria-label={doubao ? "展开常用资源 ID" : "展开模型列表"}
          aria-expanded={menuOpen}
          onClick={toggleMenu}
          id={n("model-toggle")}
        >
          <ChevronDown size={14} />
        </button>
      </div>
      {llmBenchHint && (
        <small className="voice-muted" id={n("model-bench-hint")}>
          {llmBenchHint}
        </small>
      )}
      {menuOpen && (
        <div className="voice-combo-menu" role="listbox" aria-label={`${current.label}可选模型`} id={n("model-options")}>
          <div className="voice-combo-meta">
            {remoteModels.loading ? (
              <span>正在读取服务商支持的全部模型…</span>
            ) : !presetKind && listErr ? (
              <span className="voice-combo-err">{listErr}</span>
            ) : !presetKind && remoteModels.ok === false && remoteModels.detail ? (
              <span className="voice-combo-err">
                {remoteModels.detail}（{usingPresets ? "下方仍可选择预置模型或手动输入" : "仍可直接手动输入模型名"}）
              </span>
            ) : usingPresets ? (
              <span>
                已列出 {allOptions.length} 个常用预设模型（填好密钥点“读取全量模型”可拉取账号全部可用模型）
              </span>
            ) : allOptions.length > 0 ? (
              <>
                <span>
                  {doubao
                    ? `常用资源 ID（${allOptions.length} 个）`
                    : dashscope
                      ? `支持流式合成与声音克隆的模型（${allOptions.length} 个）`
                      : gptSovits
                        ? `自建声音克隆流式引擎（${allOptions.length} 个）`
                        : matchedOptions.length === 0
                        ? onlyMatched
                          ? `该服务商返回的 ${allOptions.length} 个模型均为大模型，无${current.label}模型`
                          : `未发现专用${current.label}模型，已显示全部 ${allOptions.length} 个`
                        : matchedOptions.length < allOptions.length
                          ? onlyMatched
                            ? `已自动筛出 ${matchedOptions.length} 个${current.label}模型（共 ${allOptions.length} 个）`
                            : `全部 ${allOptions.length} 个模型（含 ${matchedOptions.length} 个${current.label}模型）`
                          : `共 ${allOptions.length} 个${current.label}模型`}
                  {filtering && filteredOptions.length !== scopedOptions.length ? ` · 筛出 ${filteredOptions.length} 个` : matchedOptions.length > 0 || !onlyMatched ? " · 输入关键词可查询" : ""}
                </span>
                <span className="voice-actions">
                  {!presetKind && matchedOptions.length < allOptions.length && (
                    <button
                      type="button"
                      className="voice-link-btn"
                      onClick={() => setShowAllModels((prev) => !prev)}
                      id={n("model-scope-toggle")}
                    >
                      {showAllModels ? `只看${current.label}（${matchedOptions.length}）` : `显示全部（${allOptions.length}）`}
                    </button>
                  )}
                  {filtering && filteredOptions.length !== scopedOptions.length && (
                    <button type="button" className="voice-link-btn" onClick={() => setFiltering(false)}>
                      清除筛选
                    </button>
                  )}
                </span>
              </>
            ) : !presetKind && remoteModels.ok === true ? (
              <span>{remoteModels.detail || "未返回可选模型，请直接手动输入"}</span>
            ) : (
              <span>先填好上方地址与密钥，点“读取模型”即可拉取全部模型</span>
            )}
          </div>
          {filteredOptions.length > 0 ? (() => {
            const MAX_VISIBLE = 80;
            const limit = Math.max(MAX_VISIBLE, activeIndex + 1);
            const visibleOptions = filteredOptions.length > limit ? filteredOptions.slice(0, limit) : filteredOptions;
            const hiddenCount = filteredOptions.length - visibleOptions.length;
            return (
              <div className="voice-combo-list">
                {visibleOptions.map((option, idx) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={option.id === form.model}
                    key={option.id}
                    className={`voice-combo-option mono${option.id === form.model ? " is-selected" : ""}${idx === activeIndex ? " is-active" : ""}`}
                    onClick={() => pickModel(option.id)}
                  >
                    <span className="voice-combo-id">{option.id}</span>
                    {(option.displayHint || option.hint) && <span className="voice-combo-hint">{option.displayHint || option.hint}</span>}
                  </button>
                ))}
                {hiddenCount > 0 && (
                  <div className="voice-combo-empty">
                    还有 {hiddenCount} 个模型未展开，输入关键词可快速筛选
                  </div>
                )}
              </div>
            );
          })() : (
            allOptions.length > 0 && !remoteModels.loading && (
              <div className="voice-combo-empty">
                {onlyMatched && matchedOptions.length === 0
                  ? `该服务商没有${current.label}模型，建议在上方顶部下拉框切换为「本地${current.label}」，或点右上角“显示全部”手动选择`
                  : `没有包含“${form.model}”的模型，可直接使用当前手动输入的名称`}
              </div>
            )
          )}
        </div>
      )}
    </div>
  );
  const voiceField =
    section === "tts" &&
    (edge ? (
      <label>
        <span>音色</span>
        <select
          className="text-input"
          disabled={sectionBusy}
          value={form.voice}
          onChange={(e) => update("voice", e.target.value)}
          id={n("model-voice")}
        >
          {form.voice && !voiceOptions.some((opt) => opt.id === form.voice) && (
            <option value={form.voice}>{form.voice}</option>
          )}
          {voiceOptions.map((opt) => (
            <option key={opt.id} value={opt.id}>
              {opt.hint ? `${opt.id}（${opt.hint}）` : opt.id}
            </option>
          ))}
        </select>
      </label>
    ) : (
      <div
        className="voice-field"
        ref={voiceComboRef}
        onBlur={(e) => {
          if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) {
            setVoiceMenuOpen(false);
          }
        }}
      >
        <div className="voice-field-head">
          <label htmlFor={n("model-voice")}>
            {doubao
              ? "音色 ID（可下拉选常用或手填）"
              : dashscope
                ? dashscopeCloneOnly
                  ? "克隆音色 ID"
                  : canCloneVoice
                    ? "音色 ID（系统音色或克隆音色）"
                    : "系统音色"
                : gptSovits
                  ? "参考音频路径（可下拉选仓库预置音色或手填）"
                  : "音色（可下拉选常用或手填）"}
          </label>
        </div>
        <div className="voice-combo-wrap">
          <input
            className="text-input mono voice-combo-input"
            disabled={cloning}
            value={form.voice}
            placeholder={
              dashscope && voiceOptions.length === 0
                ? canCloneVoice
                  ? "在下方“高级”里点“上传录音克隆音色”生成专属音色 ID"
                  : "填写系统音色名称"
                : gptSovits
                  ? String(form.model || "").toLowerCase() === "indextts"
                    ? "默认 default（服务端挂 --ref-audio examples/voice_01.wav 即可）"
                    : "服务端参考 .wav 路径（可直接填角色包自带音频，如 voices/ref.wav）"
                  : voiceOptions[0]
                    ? `如 ${voiceOptions[0].id}`
                    : "填写或下拉选择音色"
            }
            onFocus={() => {
              if (!hideEmptyVoiceToggle) setVoiceMenuOpen(true);
              if (canCloneVoice && clonedVoices.key !== currentVoicesKey) {
                loadClonedVoices(form);
              }
            }}
            onKeyDown={(e) => {
              if (e.key === "Tab" && voiceMenuOpen) {
                setVoiceMenuOpen(false);
                return;
              }
              if (e.key === "Escape" && voiceMenuOpen) {
                e.preventDefault();
                e.stopPropagation();
                setVoiceMenuOpen(false);
              }
            }}
            onChange={(e) => {
              const nextVoice = e.target.value;
              setForm((all) => applyTtsVoiceChange(all, nextVoice));
              setResult(null);
            }}
            spellCheck="false"
            autoComplete="off"
            id={n("model-voice")}
          />
          {!hideEmptyVoiceToggle && (
            <button
              type="button"
              className="voice-combo-toggle"
              disabled={cloning}
              aria-label="展开常用音色列表"
              aria-expanded={voiceMenuOpen}
              onClick={() => {
                const nextOpen = !voiceMenuOpen;
                setVoiceMenuOpen(nextOpen);
                if (nextOpen && canCloneVoice) {
                  loadClonedVoices(form);
                }
              }}
              id={n("voice-toggle")}
            >
              <ChevronDown size={14} />
            </button>
          )}
        </div>
        {voiceMenuOpen && (voiceOptions.length > 0 || (dashscope && (clonedVoices.loading || Boolean(clonedVoices.error)))) && (
          <div className="voice-combo-menu" role="listbox" aria-label="语音合成常用音色" id={n("voice-options")}>
            <div className="voice-combo-meta">
              {dashscope && clonedVoices.loading ? (
                <span>正在读取账号已克隆音色…</span>
              ) : dashscope && clonedVoices.error ? (
                <span className="voice-combo-err">{clonedVoices.error}</span>
              ) : (
                <span>
                  {dashscope && clonedVoiceOptions.length > 0
                    ? `已含账号下 ${clonedVoiceOptions.length} 个克隆音色（共 ${voiceOptions.length} 个可选，点选自动匹配绑定模型）`
                    : `推荐常用音色（共 ${voiceOptions.length} 个，也可直接手动输入）`}
                </span>
              )}
            </div>
            {voiceOptions.length > 0 && (
              <div className="voice-combo-list">
                {voiceOptions.map((opt) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={opt.id === form.voice}
                    key={opt.id}
                    className={`voice-combo-option mono${opt.id === form.voice ? " is-selected" : ""}`}
                    onClick={() => {
                      setForm((all) => applyTtsVoiceChange(all, opt.id, opt));
                      setResult(null);
                      setVoiceMenuOpen(false);
                    }}
                  >
                    <span className="voice-combo-id">{opt.id}</span>
                    {opt.hint && <span className="voice-combo-hint">{opt.hint}</span>}
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    ));
  const fixedSpeedNote = section === "tts" ? dashscopeTtsSpeedNote(form) : "";
  const speedField =
    section === "tts" && (
      <label>
        <span>
          {fixedSpeedNote
            ? "语速（当前模型固定语速）"
            : doubao || dashscope || edge || gptSovits
              ? "语速（0.5 ~ 2.0）"
              : "语速（0.25 ~ 4.0）"}
        </span>
        <input
          className="text-input"
          disabled={cloning || Boolean(fixedSpeedNote)}
          title={fixedSpeedNote || undefined}
          inputMode="decimal"
          value={form.speed}
          onChange={(e) => update("speed", e.target.value)}
        />
        {fixedSpeedNote ? (
          <small className="voice-muted" id={n("model-speed-note")}>
            {fixedSpeedNote}
          </small>
        ) : null}
      </label>
    );
  const promptField =
    section === "tts" && gptSovits && (
      <label className="voice-wide">
        <span>
          参考音频原话（{String(form.model || "").toLowerCase() === "indextts" ? "IndexTTS 可留空" : "GPT-SoVITS 建议填写，防吞字"}）
        </span>
        <input
          className="text-input"
          disabled={cloning}
          value={form.prompt_text || ""}
          placeholder={
            String(form.model || "").toLowerCase() === "indextts"
              ? "IndexTTS 无需填写参考原话，留空即可"
              : "填参考 .wav 里说的那句话（角色包一般自带；多数版本不填会报错或吞字）"
          }
          onChange={(e) => update("prompt_text", e.target.value)}
          autoComplete="off"
          id={n("model-prompt-text")}
        />
      </label>
    );

  const registryBinding = status?.registry_bindings?.[`voice_${section}`] || null;
  const boundToRegistry = registryBinding?.binding_mode === "registry_ref" || registryBinding?.binding_mode === "corrupted";

  return (
    <VoiceGroup
      id={`builtin-model-${section}`}
      title={current.label}
      summary={
        boundToRegistry
          ? `统一账本 · ${registryBinding.provider_name || registryBinding.provider_id || "异常"} / ${registryBinding.model_id || "—"}`
          : builtinModelSummary(section, entry, localOn)
      }
      tone={
        boundToRegistry
          ? (registryBinding.valid ? "ok" : "warn")
          : localOn ? (sourceView.localReady ? "ok" : "warn") : entry?.configured ? "ok" : undefined
      }
      defaultOpen={section === "llm" && !localOn && !status?.local?.colab?.active && !entry?.configured && !boundToRegistry}
      persistFold={false}
      actionLabel={profiles.length > 0 || entry?.configured ? "新增 / 修改" : "去配置"}
      dirty={dirty}
    >
      {boundToRegistry ? (
        <div
          className={`voice-hint ${registryBinding.valid ? "voice-hint--ok" : "voice-hint--bad"} voice-inline`}
          id={`voice-registry-banner-${section}`}
          role="status"
        >
          <span>
            当前云端{current.label}已由「账号与模型」统一接管（{registryBinding.provider_name || "未知账号"} · {registryBinding.model_id || "—"}
            {registryBinding.fallback?.model_id ? ` · 备用 ${registryBinding.fallback.model_id}` : ""}
            {registryBinding.reason ? ` · ${registryBinding.reason}` : ""}）。
          </span>
          <button
            type="button"
            className="voice-link-btn"
            id={`voice-registry-goto-${section}`}
            onClick={() => requestAiRegistryGoto({ slot: `voice_${section}`, view: "slots" })}
          >
            去修改 ↗
          </button>
        </div>
      ) : null}
      {localOn ? (
        <p className="voice-muted">
          当前已在上方选用本地{current.label}（{sourceView.selectedLocalModel?.label || "本地模型"}）；这里的云端配置作为备用保留。
        </p>
      ) : section === "llm" ? (
        <p className="voice-muted">选厂商、填密钥，点「测试并使用」即可；支持存多套备用（含本机 Ollama）。</p>
      ) : null}
      {(profiles.length > 0 || creatingNew) && (
        <div className="voice-profile-bar" id={n("profile-bar")} role="tablist" aria-label={`已保存的${current.label}供应商`}>
          {profiles.map((prof) => {
            const isSelected = !creatingNew && prof.id === resolvedEditingId;
            const isCurrent = prof.id === activeId && !localOn;
            return (
              <button
                type="button"
                role="tab"
                aria-selected={isSelected}
                key={prof.id}
                className={`voice-profile-pill${isSelected ? " is-selected" : ""}${isCurrent ? " is-current" : ""}`}
                disabled={sectionBusy}
                onClick={() => void selectSavedProfile(prof)}
                id={`${n("profile-item")}-${prof.id}`}
              >
                <span>{formatCloudProfileLabel(prof, section)}</span>
                {isCurrent && <small className="voice-profile-badge">使用中</small>}
              </button>
            );
          })}
          {creatingNew ? (
            <span className="voice-profile-pill is-selected" id={n("profile-new-tag")}>
              新建供应商
            </span>
          ) : (
            profiles.length < 16 && (
              <button
                type="button"
                className="voice-profile-pill voice-profile-pill--add"
                disabled={sectionBusy}
                onClick={() => void startAddProfile()}
                id={n("profile-add")}
              >
                <Plus size={12} /> 新增供应商
              </button>
            )
          )}
        </div>
      )}
      <div className="voice-preset-row" id={n("vendor-presets")}>
        <span className="voice-preset-label">常用厂商：</span>
        {(() => {
          const activePresetId = activeVendorPresetId(section, form, chosenPresetId);
          return (CLOUD_VENDOR_PRESETS[section] || []).map((preset) => {
            const isActive = activePresetId === preset.id;
            return (
              <button
                type="button"
                key={preset.id}
                className={`voice-preset-chip${isActive ? " is-active" : ""}`}
                disabled={sectionBusy || presetsDisabledAtLimit}
                title={presetsDisabledAtLimit ? "最多 16 个，先删一个" : undefined}
                onClick={() => void applyVendorPreset(preset)}
                id={`${n("preset")}-${preset.id}`}
              >
                {preset.label}
              </button>
            );
          });
        })()}
        {presetsDisabledAtLimit && <span className="voice-muted">最多 16 个，先删一个</span>}
      </div>
      <div className="voice-form-grid">
        {view.showUrl && urlField}
        {keyField}
        {view.showModel && modelField}
        {voiceField}
      </div>
      <AdvancedFold
        id={n("advanced")}
        hint={view.preset ? "地址、接口类型、模型、备注名等" : ""}
        autoOpen={advancedAutoOpen}
      >
        <div className="voice-form-grid">
          {nameField}
          {kindField}
          {!view.showUrl && urlField}
          {!view.showModel && modelField}
          {speedField}
          {promptField}
          {cloneField}
        </div>
        <div className="voice-final mono">
          {entry?.configured && !dirty ? "已保存接口地址：" : "将请求的接口地址："}
          {gatewayAudioErr ? `—（当前服务商不支持${current.label}接口）` : finalUrl(section, form.url, form.kind, form.model) || "—"}
        </div>
      </AdvancedFold>
      {gatewayAudioErr && (
        <div className="voice-hint voice-hint--bad" id={n("gateway-audio-error")}>
          {gatewayAudioErr}
        </div>
      )}
      {alibabaTtsHint && !gatewayAudioErr && (
        <div className="voice-hint voice-hint--warn" id={n("alibaba-tts-hint")}>
          <span>{alibabaTtsHint.message}</span>
          <button
            type="button"
            className="btn btn-ghost voice-inline-btn"
            onClick={applyDashscopeKind}
            disabled={sectionBusy}
            id={n("use-dashscope")}
          >
            {alibabaTtsHint.actionLabel}
          </button>
        </div>
      )}
      {endpointMismatch && (
        <div className="voice-hint voice-hint--warn" id={n("endpoint-mismatch")}>
          <span>{endpointMismatch.message}</span>
          <button
            type="button"
            className="btn btn-ghost voice-inline-btn"
            onClick={applySuggestedEndpoint}
            disabled={sectionBusy}
            id={n("fix-endpoint")}
          >
            {endpointMismatch.actionLabel}
          </button>
        </div>
      )}
      {v1Suggestion && !endpointMismatch && (
        <div className="voice-hint voice-hint--warn" id={n("v1-suggestion")}>
          <span>这个服务的接口在 /v1 下：只填域名时模型列表读得到，但对话和测试会失败。</span>
          <button
            type="button"
            className="btn btn-ghost voice-inline-btn"
            onClick={applyV1Suggestion}
            disabled={sectionBusy}
            id={n("use-v1")}
          >
            改用 {v1Suggestion}
          </button>
        </div>
      )}
      {!menuOpen && !endpointMismatch && !test && inlineListError && (
        <div className="voice-hint voice-hint--bad" id={n("models-list-error")}>
          读取模型列表未通过：{inlineListError}（也可直接手动输入模型名后点“测试连接”）
        </div>
      )}
      {loopbackHint && (
        <div className="voice-hint voice-hint--warn" id={n("loopback-hint")}>
          <span>
            {indexTts
              ? "这台电脑就能跑 IndexTTS，不用手动起服务：点「改用本机声音克隆」，MOSS 会自动下载、启动并试听。"
              : "这台电脑可以一键准备 GPT-SoVITS，不用手动安装：点「改用本机 GPT-SoVITS」，MOSS 会自动下载、启动并试听。"}
          </span>
          <button
            type="button"
            className="btn btn-ghost voice-inline-btn"
            onClick={() => gotoManagedClone(managedEngine)}
            id={n("use-managed-clone")}
          >
            {indexTts ? "改用本机声音克隆" : "改用本机 GPT-SoVITS"}
          </button>
          {!indexTts && (
            <span className="voice-muted">
              已自己装好 GPT-SoVITS？在它的目录运行：
              <code id={n("loopback-command")}>{gptSovitsStartCommand}</code>
              <button type="button" className="btn btn-ghost voice-inline-btn" onClick={copyStartCommand} id={n("copy-start-command")}>
                {commandCopied ? "已复制" : "复制命令"}
              </button>
            </span>
          )}
        </div>
      )}
      {test ? (
        <div className={`voice-hint voice-hint--${test.ok ? "ok" : "bad"}`} id={n("model-result")}>
          <span>
            {test.ok ? "测试通过" : "测试未通过"}
            {typeof test.elapsed_ms === "number" ? ` · ${(test.elapsed_ms / 1000).toFixed(1)} s` : ""} · {test.detail}
            {test.ok && test.fingerprint !== sectionFingerprint(section, form) && "（测试后内容已修改，请重新测试）"}
          </span>
          {section === "tts" && test.ok && test.audio_data_url && (
            <button
              type="button"
              className="btn btn-ghost voice-inline-btn"
              onClick={toggleAudioPreview}
              id={n("model-play")}
            >
              {playingAudio ? <Square size={12} /> : <Volume2 size={13} />}
              {playingAudio ? "停止试听" : "试听语音"}
            </button>
          )}
          {section === "tts" && !test.ok && String(test.detail || "").includes("本机声音克隆") && (
            <button
              type="button"
              className="btn btn-ghost voice-inline-btn"
              onClick={() => gotoManagedClone(managedEngine)}
              id={n("goto-managed-clone")}
            >
              去本机声音克隆
            </button>
          )}
        </div>
      ) : indexTts && loopbackHint ? null : gptSovits ? (
        <p className="voice-muted" id={n("clone-guide")}>
          {String(form.model || "").toLowerCase() === "indextts"
            ? "仓库 scripts/voice-bridge/voices/ 已内置晓晓、云希等 4 套参考干声，运行同目录 indextts_server.py 即自动挂载，下拉即选。"
            : "将仓库 scripts/voice-bridge/voices/ 拷到服务端根目录，即可在上方下拉一键切换晓晓、云希等 4 套预置音色（自动带入原话）。"}
        </p>
      ) : null}
      <SaveBar
        id={n("model-save")}
        target={`${current.label}设置`}
        dirty={dirty}
        busy={sectionBusy}
        saving={localBusy === `builtin-save-${section}`}
        blocked={saveEnabled ? "" : directSaveKind ? sectionInputError(section, form) : "先测试连接，通过后才能保存"}
        primaryOverride={
          dirty && !isSectionBlank(form) ? (
            <>
              <button
                type="button"
                className="btn btn-primary"
                onClick={runTestAndUse}
                disabled={sectionBusy}
                id={n("model-test-and-use")}
                title="测试通过后保存，并设为当前使用"
              >
                <FlaskConical size={13} />{" "}
                {localBusy === `builtin-test-${section}`
                  ? "测试中…"
                  : localBusy === `builtin-save-${section}`
                    ? "保存中…"
                    : localBusy === `builtin-activate-${section}`
                      ? "切换中…"
                      : "测试并使用"}
              </button>
              {/* 已经测试通过（或无需先测）才给「只保存」：存下来作备用，不切换当前使用（n211） */}
              {saveEnabled && (
                <button
                  type="button"
                  className="btn btn-ghost"
                  onClick={() => void save()}
                  disabled={sectionBusy}
                  id={n("model-save")}
                  title="只保存，不改当前使用的供应商"
                >
                  只保存
                </button>
              )}
            </>
          ) : null
        }
        result={result}
        onSave={() => void save()}
        extra={
          <>
            {/* n213：表单改过时「测试并保存」/「保存」就是主动作，单独的测试只在内容没改（或无需先测即可保存）时给；
                合成要先听一下再决定存不存，「测试试听」始终保留（保存会清掉试听） */}
            {(!dirty || directSaveKind || section === "tts") && (
              <button type="button" className="btn btn-ghost" onClick={runTest} disabled={sectionBusy || isSectionBlank(form)} id={n("model-test")}>
                <FlaskConical size={13} /> {localBusy === `builtin-test-${section}` ? "测试中…" : section === "tts" ? "测试试听" : "测试连接"}
              </button>
            )}
            {!creatingNew && selectedProfile && (selectedProfile.id !== activeId || otherSourceOn) && !dirty && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={activateCurrentProfile}
                disabled={sectionBusy}
                id={n("profile-activate")}
              >
                <Check size={13} /> 设为当前使用
              </button>
            )}
            {creatingNew && profiles.length > 0 ? (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={cancelNewProfile}
                disabled={sectionBusy}
                id={n("profile-cancel-new")}
              >
                取消新建
              </button>
            ) : (
              (selectedProfile || entry?.configured) && (
                <button type="button" className="btn btn-ghost" onClick={clear} disabled={sectionBusy} id={n("model-clear")}>
                  <Trash2 size={13} /> 删除此项
                </button>
              )
            )}
          </>
        }
      />
    </VoiceGroup>
  );
}

export { BuiltinModelGroup };
