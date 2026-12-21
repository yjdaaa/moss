import React, { useEffect, useRef, useState } from "react";
import { FlaskConical, Trash2, ChevronDown, RefreshCw, Plus, Check } from "lucide-react";
import { showConfirm } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import { SaveBar, VoiceGroup } from "../VoiceLayout.jsx";
import { requestAiRegistryGoto } from "../../aiRegistryFocus.js";
import { clearRemoteModelsCacheByUrl } from "./remoteModelsCache.js";
import { AdvancedFold } from "./AdvancedFold.jsx";
import {
  CLOUD_VENDOR_PRESETS,
  DEFAULT_JEV_DECISIONS_URL,
  DEFAULT_JEV_MODEL,
  JEV_PRESET_MODELS,
  TYPESAFE_JEV_PRESET_MODELS,
  TYPESAFE_SYSTEMONE_URL,
  VOICE_START_NEW_PROFILE_EVENT,
  activeVendorPresetId,
  applyJevFormFieldUpdate,
  builtinJevForm,
  builtinJevKeyPlaceholder,
  builtinJevSavePayload,
  builtinJevSummary,
  builtinSectionSourceView,
  canonicalLocalJevModel,
  cleanUrlInput,
  formatCloudProfileLabel,
  generateProfileId,
  isJevUnfinishedHoldSupported,
  isOfficialCloudJevUrl,
  isOpenRouterHttpsUrl,
  isSpecificLocalJevInstalled,
  isTypeSafeHttpsUrl,
  jevCloudProfiles,
  jevFeedbackView,
  jevFingerprint,
  jevModelError,
  jevPresetModelsForUrl,
  jevUrlError,
  localSettingsForm,
  sameCloudOriginKey,
  syncJevDraft,
  savedNoteText,
  voiceErrorText,
} from "../../voiceState.js";
import { restartEffect, JEV_GROUP_TITLE, focusJevSwitch, focusLocalModel } from "./shared.js";

/** OpenRouter · Jev 决策模型配置卡片（支持多供应商保存与切换；与右上角系统设置共享当前激活 jev_api_key 与加工反馈开关）。 */
function BuiltinJevGroup({ builtin }) {
  const { status, setStatus, busy } = builtin;
  const hasProfilesArray = Array.isArray(status?.jev?.profiles);
  const profiles = jevCloudProfiles(status);
  const activeId = status?.jev?.active_id || profiles[0]?.id || "default";
  const [creatingNew, setCreatingNew] = useState(false);
  const [editingId, setEditingId] = useState(activeId);
  const resolvedEditingId =
    !creatingNew && profiles.length > 0 && !profiles.some((p) => p.id === editingId) ? activeId : editingId;
  const selectedProfile = !creatingNew ? profiles.find((p) => p.id === resolvedEditingId) || null : null;
  const baseline = creatingNew
    ? {
        profile_id: resolvedEditingId,
        name: "",
        url: DEFAULT_JEV_DECISIONS_URL,
        api_key: "",
        model: DEFAULT_JEV_MODEL,
        voice_enabled: Boolean(status?.jev?.voice_enabled ?? status?.local?.settings?.jev_filter_enabled),
        feedback_enabled: Boolean(status?.jev?.feedback_enabled),
      }
    : hasProfilesArray
      ? builtinJevForm(status, resolvedEditingId)
      : builtinJevForm(status);
  const baselineSig = JSON.stringify(baseline);
  const [form, setForm] = useState(baseline);
  const prevBaselineRef = useRef(baseline);
  const prevActiveIdRef = useRef(activeId);
  const startAddProfileRef = useRef(null);
  const opSeqRef = useRef(0);
  const [test, setTest] = useState(null);
  const [result, setResult] = useState(null);
  const [localBusy, setLocalBusy] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const [chosenPresetId, setChosenPresetId] = useState("");
  const [remoteModels, setRemoteModels] = useState({ loading: false, ok: false, models: [], detail: "" });
  const [detailResult, setDetailResult] = useState(null);
  // 勾选即生效：请求在途时先按点选的值显示，成功后以保存回来的状态为准，失败就退回去
  const [detailPending, setDetailPending] = useState({});
  const comboRef = useRef(null);
  const formRef = useRef(form);
  formRef.current = form;
  // 「测试并保存」要在测试结束后用最新的 save，而不是点击那一刻渲染出来的旧闭包
  const saveRef = useRef(null);
  const lastPresetSnapshotRef = useRef("");

  // 已保存的设置内容（签名）变了才同步草稿；运行时读最新的 baseline
  const latestBaselineRef = useRef(baseline);
  useEffect(() => {
    latestBaselineRef.current = baseline;
  });
  useEffect(() => {
    if (creatingNew) return;
    const prev = prevBaselineRef.current;
    const next = latestBaselineRef.current;
    setForm((current) => syncJevDraft(prev, next, current));
    if (prev.model !== next.model || prev.url !== next.url || prev.profile_id !== next.profile_id) {
      setTest(null);
    }
    prevBaselineRef.current = next;
  }, [baselineSig, creatingNew]);

  useEffect(() => {
    if (!menuOpen) return undefined;
    const onPointerDown = (event) => {
      if (comboRef.current && !comboRef.current.contains(event.target)) {
        setMenuOpen(false);
      }
    };
    // 同上：click 时再收起，避免下方按钮在按下与松开之间移位而丢失点击。
    document.addEventListener("click", onPointerDown);
    return () => document.removeEventListener("click", onPointerDown);
  }, [menuOpen]);

  const sourceView = builtinSectionSourceView("jev", status);
  const localOn = sourceView.localOn;
  const feedbackView = jevFeedbackView(status);
  const rawJevModel = status?.local?.settings?.jev_model || status?.jev?.model || DEFAULT_JEV_MODEL;
  const activeLocalId = canonicalLocalJevModel(rawJevModel);
  const isCurrentLocal = Boolean(activeLocalId);
  const localInstalled = activeLocalId ? isSpecificLocalJevInstalled(status, activeLocalId) : false;
  const hasUrlField = hasProfilesArray || creatingNew || "url" in form;
  const rawUrlInput = hasUrlField ? String(form.url ?? "").trim() : (status?.jev?.url || DEFAULT_JEV_DECISIONS_URL);
  const currentUrl = cleanUrlInput(rawUrlInput);
  const isOpenRouterOrigin = isOpenRouterHttpsUrl(currentUrl);
  const isTypeSafeOrigin = isTypeSafeHttpsUrl(currentUrl);
  const isOfficialCloudOrigin = isOfficialCloudJevUrl(currentUrl);
  const savedOriginUrl = selectedProfile?.url || status?.jev?.url || DEFAULT_JEV_DECISIONS_URL;
  const ownProfileKeySet = creatingNew
    ? false
    : selectedProfile
      ? Boolean(selectedProfile.key_set) &&
        sameCloudOriginKey(currentUrl || DEFAULT_JEV_DECISIONS_URL, selectedProfile.url || DEFAULT_JEV_DECISIONS_URL)
      : Boolean(status?.jev?.key_set) &&
        sameCloudOriginKey(currentUrl || DEFAULT_JEV_DECISIONS_URL, savedOriginUrl);
  const keyReady = Boolean(
    ownProfileKeySet ||
      (isOpenRouterOrigin && status?.jev?.openrouter_llm_key_set) ||
      (!creatingNew && !selectedProfile && !isCurrentLocal && isOpenRouterOrigin && status?.local?.jev_key_configured)
  );
  const typedKey = String(form.api_key || "").trim();
  const modelChanged = String(form.model || "").trim() !== baseline.model;
  const urlChanged =
    hasUrlField &&
    currentUrl !== (cleanUrlInput(baseline.url || DEFAULT_JEV_DECISIONS_URL) || DEFAULT_JEV_DECISIONS_URL);
  const nameChanged = String(form.name || "").trim() !== String(baseline.name || "").trim();
  const keyOrModelChanged = Boolean(typedKey) || modelChanged || urlChanged;
  const formModified =
    keyOrModelChanged ||
    nameChanged ||
    form.voice_enabled !== baseline.voice_enabled ||
    form.feedback_enabled !== baseline.feedback_enabled;
  const dirty = creatingNew || formModified;
  const presetsDisabledAtLimit = !creatingNew && Boolean(selectedProfile) && profiles.length >= 16;

  useEffect(() => {
    if (prevActiveIdRef.current !== activeId) {
      prevActiveIdRef.current = activeId;
      if (!dirty && !creatingNew) {
        setEditingId(activeId);
        const nextBase = hasProfilesArray ? builtinJevForm(status, activeId) : builtinJevForm(status);
        prevBaselineRef.current = nextBase;
        setForm(nextBase);
        setTest(null);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeId]);

  useEffect(() => {
    const onStartNew = (event) => {
      if (event?.detail?.section !== "jev") return;
      void startAddProfileRef.current?.();
    };
    globalThis.addEventListener?.(VOICE_START_NEW_PROFILE_EVENT, onStartNew);
    return () => globalThis.removeEventListener?.(VOICE_START_NEW_PROFILE_EVENT, onStartNew);
  }, []);
  const disablingBothSwitches = !form.voice_enabled && !form.feedback_enabled;
  const preserveLocalWithoutCloudKey =
    !creatingNew && isCurrentLocal && !modelChanged && !urlChanged && !typedKey && (localInstalled || disablingBothSwitches);
  const cloudInputErr =
    (hasUrlField && !currentUrl ? "请填写 Jev 决策接口地址" : "") ||
    jevUrlError(rawUrlInput) ||
    jevModelError(form.model, currentUrl) ||
    (!keyReady && !typedKey ? (isTypeSafeOrigin ? "请填写 TypeSafe API Key" : "请填写 API Key") : "");
  const inputErr = preserveLocalWithoutCloudKey ? "" : cloudInputErr;
  const currentFp = jevFingerprint(form);
  const needsTest = preserveLocalWithoutCloudKey ? false : creatingNew || !keyReady || keyOrModelChanged;
  const saveEnabled = !inputErr && (!needsTest || Boolean(test?.ok && test.fingerprint === currentFp));
  const sectionBusy = Boolean(busy || localBusy);
  const presetModelsForOrigin = jevPresetModelsForUrl(currentUrl);
  const mergedOptions = (() => {
    const map = new Map();
    for (const item of presetModelsForOrigin) map.set(item.id, item);
    for (const id of remoteModels.models) {
      if (!map.has(id)) map.set(id, { id, hint: "在线可选模型" });
    }
    return [...map.values()];
  })();

  const update = (key, value) => {
    if (key === "url" && chosenPresetId && chosenPresetId !== "custom") {
      setChosenPresetId("");
    }
    setForm((prev) => applyJevFormFieldUpdate(prev, key, value));
    setResult(null);
  };

  const confirmDiscard = () =>
    showConfirm("有未保存的改动，切换后会丢弃，继续吗？", {
      title: "丢弃未保存的改动？",
      tone: "warning",
      confirmText: "继续",
    });

  const selectSavedProfile = async (prof) => {
    if (!creatingNew && prof.id === resolvedEditingId) return;
    if (formModified && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(prof.id);
    const nextBase = builtinJevForm(status, prof.id);
    prevBaselineRef.current = nextBase;
    setForm(nextBase);
    setMenuOpen(false);
    setTest(null);
    setResult(null);
  };

  const startAddProfile = async () => {
    if (profiles.length >= 16) return;
    if (formModified && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const nextId = profiles.length === 0 ? "default" : generateProfileId("jev");
    setCreatingNew(profiles.length > 0);
    setEditingId(nextId);
    setForm({
      profile_id: nextId,
      name: "",
      url: DEFAULT_JEV_DECISIONS_URL,
      api_key: "",
      model: DEFAULT_JEV_MODEL,
      voice_enabled: Boolean(status?.jev?.voice_enabled ?? status?.local?.settings?.jev_filter_enabled),
      feedback_enabled: Boolean(status?.jev?.feedback_enabled),
    });
    setMenuOpen(false);
    setTest(null);
    setResult(null);
  };
  startAddProfileRef.current = startAddProfile;

  const cancelNewProfile = () => {
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(activeId);
    const nextBase = hasProfilesArray ? builtinJevForm(status, activeId) : builtinJevForm(status);
    prevBaselineRef.current = nextBase;
    setForm(nextBase);
    setMenuOpen(false);
    setTest(null);
    setResult(null);
  };

  const applyVendorPreset = async (preset) => {
    if (presetsDisabledAtLimit) return;
    const untouchedPreset =
      Boolean(lastPresetSnapshotRef.current) && JSON.stringify(form) === lastPresetSnapshotRef.current;
    if (formModified && !untouchedPreset && !(await confirmDiscard())) return;
    let targetPid = resolvedEditingId || "default";
    const isCustom = preset.id === "custom";
    if (!creatingNew && selectedProfile) {
      targetPid = generateProfileId("jev");
      setCreatingNew(true);
      setEditingId(targetPid);
    }
    const nextForm = {
      ...form,
      profile_id: targetPid,
      api_key: "",
      name: isCustom ? "" : preset.name || "",
      url: isCustom ? "" : preset.url || DEFAULT_JEV_DECISIONS_URL,
      model: preset.model || DEFAULT_JEV_MODEL,
    };
    lastPresetSnapshotRef.current = JSON.stringify(nextForm);
    setChosenPresetId(preset.id);
    setForm(nextForm);
    setMenuOpen(false);
    setTest(null);
    setResult(null);
  };

  const activateCurrentProfile = async () => {
    if (!selectedProfile) return;
    setLocalBusy("builtin-activate-jev");
    setResult(null);
    try {
      const next = await voiceApi.localSave({
        jev_filter_enabled: true,
        jev_active_profile: selectedProfile.id,
      });
      setStatus(next);
      setResult({
        ok: true,
        text: `已切换当前 Jev 为「${formatCloudProfileLabel(selectedProfile, "jev")}」 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setResult({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      setLocalBusy("");
    }
  };

  const fetchModels = async () => {
    const seq = ++opSeqRef.current;
    setRemoteModels((prev) => ({ ...prev, loading: true }));
    try {
      const req = { api_key: form.api_key };
      if (form.profile_id && !creatingNew) req.profile_id = form.profile_id;
      if (form.url) req.url = cleanUrlInput(form.url);
      const outcome = await voiceApi.builtinModelsList("jev", req);
      if (opSeqRef.current !== seq) return;
      setRemoteModels({
        loading: false,
        ok: Boolean(outcome.ok),
        models: Array.isArray(outcome.models) ? outcome.models : [],
        detail: outcome.detail || "",
      });
      setMenuOpen(true);
    } catch (error) {
      if (opSeqRef.current !== seq) return;
      setRemoteModels({ loading: false, ok: false, models: [], detail: voiceErrorText(error) });
      setMenuOpen(true);
    }
  };

  const runTest = async () => {
    const err = cloudInputErr;
    if (err) {
      setTest({ ok: false, detail: err, fingerprint: "" });
      return false;
    }
    const seq = ++opSeqRef.current;
    setLocalBusy("builtin-test-jev");
    setResult(null);
    const fp = jevFingerprint(form);
    try {
      const req = { api_key: form.api_key, model: form.model };
      if (form.profile_id && !creatingNew) req.profile_id = form.profile_id;
      if (form.url) req.url = cleanUrlInput(form.url);
      const outcome = await voiceApi.builtinModelsTest("jev", req);
      if (opSeqRef.current !== seq) return false;
      setTest({ ...outcome, fingerprint: outcome.ok ? fp : "" });
      return Boolean(outcome.ok) && jevFingerprint(formRef.current) === fp;
    } catch (error) {
      if (opSeqRef.current === seq) {
        setTest({ ok: false, detail: voiceErrorText(error), fingerprint: "" });
      }
      return false;
    } finally {
      if (opSeqRef.current === seq) {
        setLocalBusy("");
      }
    }
  };

  // `tested`：刚由「测试并保存」测通，不再按渲染时的旧测试状态拦
  const save = async ({ tested = false } = {}) => {
    if (!saveEnabled && !tested) return;
    const seq = ++opSeqRef.current;
    setLocalBusy("builtin-save-jev");
    setResult(null);
    try {
      const targetPid = form.profile_id || resolvedEditingId || "default";
      const shouldActivate = creatingNew || profiles.length === 0;
      const submitForm =
        hasProfilesArray || creatingNew || form.profile_id
          ? {
              ...form,
              profile_id: targetPid,
              is_creating_new: shouldActivate,
              ...(shouldActivate ? { active_profile: targetPid } : {}),
            }
          : {
              ...form,
              is_creating_new: shouldActivate,
              ...(shouldActivate ? { active_profile: "default" } : {}),
            };
      const submittedKey = String(form.api_key || "").trim();
      const next = await voiceApi.builtinModelsSave({
        jev: builtinJevSavePayload(status, submitForm, baseline),
      });
      if (submittedKey) {
        clearRemoteModelsCacheByUrl(form.url || DEFAULT_JEV_DECISIONS_URL);
      }
      const nextHasProfiles = Array.isArray(next?.jev?.profiles);
      const savedPid = submitForm.profile_id || next?.jev?.active_id || "default";
      lastPresetSnapshotRef.current = "";
      setChosenPresetId("");
      setCreatingNew(false);
      setEditingId(savedPid);
      prevActiveIdRef.current = next?.jev?.active_id || activeId;
      const nextBaseline = nextHasProfiles ? builtinJevForm(next, savedPid) : builtinJevForm(next);
      prevBaselineRef.current = nextBaseline;
      setStatus(next);
      setForm(nextBaseline);
      setTest(null);
      setResult({ ok: true, text: savedNoteText("Jev 决策模型", restartEffect(next)) });
    } catch (error) {
      setResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      if (opSeqRef.current === seq) {
        setLocalBusy("");
      }
    }
  };

  saveRef.current = save;

  // n213 ⑤：「测试并保存」= 先测试、通过才保存；测试没过不保存。
  // 测试期间表单有任何改动（包括备注名、反馈勾选，它们不在测试指纹里）就不保存，免得用旧内容覆盖新输入；用户确认后再点保存。
  const runTestAndSave = async () => {
    const snapshot = JSON.stringify(form);
    const ok = await runTest();
    if (ok && JSON.stringify(formRef.current) === snapshot) {
      await saveRef.current?.({ tested: true });
    }
  };

  // Jev 细项：勾选即生效（n213 ④ B3），只提交这一项，不经上面的保存按钮
  const detailSettings = { ...localSettingsForm(status?.local?.settings), ...detailPending };
  const unfinishedHoldSupported = isJevUnfinishedHoldSupported(detailSettings, status);
  const applyDetail = async (key, value) => {
    builtin.setBusy(`local-save-jev-${key}`);
    setDetailResult(null);
    setDetailPending((prev) => ({ ...prev, [key]: value }));
    try {
      const next = await voiceApi.localSave({ [key]: value });
      setStatus(next);
      setDetailResult({ ok: true, text: savedNoteText("Jev 细项", restartEffect(next)) });
    } catch (error) {
      setDetailResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      setDetailPending((prev) => {
        const rest = { ...prev };
        delete rest[key];
        return rest;
      });
      builtin.setBusy("");
    }
  };

  const clear = async () => {
    const deletingSingleFromMany = Boolean(selectedProfile && profiles.length > 1);
    const labelName = selectedProfile ? formatCloudProfileLabel(selectedProfile, "jev") : "Jev";
    const keyKindLabel = isTypeSafeOrigin ? "TypeSafe API Key" : isOpenRouterOrigin ? "OpenRouter API Key" : "API Key";
    const ok = await showConfirm(
      deletingSingleFromMany
        ? `删除已保存的 Jev 供应商“${labelName}”及其本机密钥？其余 ${profiles.length - 1} 套配置会保留。`
        : `将删除本机保存的 Jev ${keyKindLabel}，并同时关闭语音 Jev 筛选与加工反馈判断。`,
      {
        title: deletingSingleFromMany ? "删除 Jev 供应商" : "删除 Jev 密钥与配置",
        danger: true,
        confirmText: "删除",
      },
    );
    if (!ok) return;
    const seq = ++opSeqRef.current;
    setLocalBusy("builtin-clear-jev");
    setResult(null);
    try {
      const next = deletingSingleFromMany
        ? await voiceApi.builtinModelsSave({ jev: { delete_profile_id: selectedProfile.id } })
        : await voiceApi.builtinModelsSave({}, ["jev"]);
      clearRemoteModelsCacheByUrl(selectedProfile?.url || form.url || DEFAULT_JEV_DECISIONS_URL);
      const nextHasProfiles = Array.isArray(next?.jev?.profiles);
      const nextPid = next?.jev?.active_id || "default";
      lastPresetSnapshotRef.current = "";
      setChosenPresetId("");
      setCreatingNew(false);
      setEditingId(nextPid);
      prevActiveIdRef.current = nextPid;
      const nextBaseline = nextHasProfiles ? builtinJevForm(next, nextPid) : builtinJevForm(next);
      prevBaselineRef.current = nextBaseline;
      setStatus(next);
      setForm(nextBaseline);
      setTest(null);
      setResult({
        ok: true,
        text: deletingSingleFromMany
          ? `已删除 Jev 供应商“${labelName}” · ${restartEffect(next)}`
          : `已删除 Jev 密钥与配置 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setResult({ ok: false, text: `删除失败：${voiceErrorText(error)}` });
    } finally {
      if (opSeqRef.current === seq) {
        setLocalBusy("");
      }
    }
  };

  // 默认（官方预设地址 + 对应内置预设模型 + 没写自定义备注名）以外，或测试出错时，“高级”自动展开
  const jevPresetNames = CLOUD_VENDOR_PRESETS.jev.map((item) => item.name).filter(Boolean);
  const trimmedFormModel = String(form.model || "").trim();
  const isDefaultPresetEndpointAndModel =
    (currentUrl === DEFAULT_JEV_DECISIONS_URL && JEV_PRESET_MODELS.some((item) => item.id === trimmedFormModel)) ||
    (currentUrl === TYPESAFE_SYSTEMONE_URL && TYPESAFE_JEV_PRESET_MODELS.some((item) => item.id === trimmedFormModel));
  const jevAdvancedAutoOpen =
    chosenPresetId === "custom" ||
    (hasUrlField ? !isDefaultPresetEndpointAndModel : !JEV_PRESET_MODELS.some((item) => item.id === trimmedFormModel)) ||
    (Boolean(String(form.name || "").trim()) && !jevPresetNames.includes(String(form.name || "").trim())) ||
    Boolean(test && !test.ok);

  const jevRegistryBinding = status?.registry_bindings?.voice_jev || null;
  const jevBoundToRegistry =
    jevRegistryBinding?.binding_mode === "registry_ref" || jevRegistryBinding?.binding_mode === "corrupted";

  return (
    <VoiceGroup
      id="builtin-model-jev"
      title={JEV_GROUP_TITLE}
      summary={
        jevBoundToRegistry
          ? `统一账本 · ${jevRegistryBinding.provider_name || "异常"} / ${jevRegistryBinding.model_id || "—"}`
          : builtinJevSummary(status)
      }
      persistFold={false}
      actionLabel={profiles.length > 0 || status?.jev?.key_set ? "新增 / 修改" : "去配置"}
      dirty={dirty}
    >
      {jevBoundToRegistry ? (
        <div
          className={`voice-hint ${jevRegistryBinding.valid ? "voice-hint--ok" : "voice-hint--bad"} voice-inline`}
          id="voice-registry-banner-jev"
          role="status"
        >
          <span>
            云端 Jev 已由「账号与模型」统一接管（{jevRegistryBinding.provider_name || "未知账号"} · {jevRegistryBinding.model_id || "—"}
            {jevRegistryBinding.reason ? ` · ${jevRegistryBinding.reason}` : ""}）。本页仍可开关筛选。
          </span>
          <button
            type="button"
            className="voice-link-btn"
            id="voice-registry-goto-jev"
            onClick={() => requestAiRegistryGoto({ slot: "voice_jev", view: "slots" })}
          >
            去修改 ↗
          </button>
        </div>
      ) : null}
      {localOn && (
        <p className="voice-muted">
          顶部已选用本地 Jev（{sourceView.selectedLocalModel?.label || activeLocalId}）；这里的云端配置作为备用保留，可随时在顶部切回。
        </p>
      )}
      <p className="voice-muted">
        语音识别后、大模型前的轻量分流（续听半截话、口语快答、按需挂工具与筛选记忆），不授权任何设备动作。
      </p>
      <div className="voice-inline" id="voice-builtin-jev-voice-state">
        <span>
          语音对话粗筛：<b>{baseline.voice_enabled ? (localOn ? "已开启（用本地模型）" : "已开启（用云端）") : "未开启"}</b>
        </span>
        <button type="button" className="voice-link-btn" onClick={focusJevSwitch} id="voice-builtin-jev-goto-switch">
          去顶部切换
        </button>
      </div>
      <div className="voice-inline" id="voice-builtin-jev-source">
        <span>
          来源：
          {isCurrentLocal
            ? `本地模型 ${sourceView.selectedLocalModel?.label || activeLocalId}（${localInstalled ? "已下载" : "未下载"}）`
            : `云端 ${sourceView.cloudModel}（${sourceView.cloudConfigured ? "已配密钥" : "未填密钥"}）`}
        </span>
        {isCurrentLocal && !localInstalled && (
          <button type="button" className="voice-link-btn" onClick={() => focusLocalModel(activeLocalId)} id="voice-builtin-jev-goto-download">
            缺本地模型 · 去下载
          </button>
        )}
      </div>
      {(profiles.length > 0 || creatingNew) && (
        <div className="voice-profile-bar" id="voice-builtin-profile-bar-jev" role="tablist" aria-label="已保存的 Jev 云端供应商">
          {profiles.map((prof) => {
            const isSelected = !creatingNew && prof.id === resolvedEditingId;
            const isCurrent = prof.id === activeId && !localOn && baseline.voice_enabled;
            return (
              <button
                type="button"
                role="tab"
                aria-selected={isSelected}
                key={prof.id}
                className={`voice-profile-pill${isSelected ? " is-selected" : ""}${isCurrent ? " is-current" : ""}`}
                disabled={sectionBusy}
                onClick={() => void selectSavedProfile(prof)}
                id={`voice-builtin-profile-item-jev-${prof.id}`}
              >
                <span>{formatCloudProfileLabel(prof, "jev")}</span>
                {isCurrent && <small className="voice-profile-badge">使用中</small>}
              </button>
            );
          })}
          {creatingNew ? (
            <span className="voice-profile-pill is-selected" id="voice-builtin-profile-new-tag-jev">
              新建供应商
            </span>
          ) : (
            profiles.length < 16 && (
              <button
                type="button"
                className="voice-profile-pill voice-profile-pill--add"
                disabled={sectionBusy}
                onClick={() => void startAddProfile()}
                id="voice-builtin-profile-add-jev"
              >
                <Plus size={12} /> 新增供应商
              </button>
            )
          )}
        </div>
      )}
      <div className="voice-preset-row" id="voice-builtin-vendor-presets-jev">
        <span className="voice-preset-label">常用预设：</span>
        {(() => {
          const effectiveUrl = hasUrlField ? currentUrl : DEFAULT_JEV_DECISIONS_URL;
          const activePresetId = activeVendorPresetId("jev", { ...form, url: effectiveUrl }, chosenPresetId);
          return CLOUD_VENDOR_PRESETS.jev.map((preset) => {
            const isPresetActive = activePresetId === preset.id;
            return (
              <button
                type="button"
                key={preset.id}
                className={`voice-preset-chip${isPresetActive ? " is-active" : ""}`}
                disabled={sectionBusy || presetsDisabledAtLimit}
                title={presetsDisabledAtLimit ? "最多 16 个，先删一个" : undefined}
                onClick={() => void applyVendorPreset(preset)}
                id={`voice-builtin-preset-jev-${preset.id}`}
              >
                {preset.label}
              </button>
            );
          });
        })()}
        {presetsDisabledAtLimit && <span className="voice-muted">最多 16 个，先删一个</span>}
      </div>
      <div className="voice-form-grid">
        <div className="voice-field">
          <div className="voice-field-head">
            <label htmlFor="voice-builtin-apikey-jev">API Key（不回显；留空则沿用已保存）</label>
          </div>
          <input
            className="text-input mono"
            type="password"
            autoComplete="off"
            value={form.api_key}
            placeholder={builtinJevKeyPlaceholder(
              status,
              creatingNew ? { key_set: false } : selectedProfile,
              currentUrl,
            )}
            onChange={(e) => update("api_key", e.target.value)}
            id="voice-builtin-apikey-jev"
          />
        </div>
        <label className="voice-check voice-wide">
          <input
            type="checkbox"
            checked={form.feedback_enabled}
            onChange={(e) => update("feedback_enabled", e.target.checked)}
            id="voice-builtin-jev-feedback-enabled"
          />
          <span>
            {!localOn && !isOfficialCloudOrigin
              ? "加工反馈判断（只支持官方 OpenRouter / TypeSafe / 本地 Jev；自定义中转仅用于语音筛选）"
              : "加工反馈判断（用同把密钥与当前 Jev 模型判断“太焦、太浅、切不透”并给调参建议）"}
          </span>
        </label>
        {!localOn && !isOfficialCloudOrigin && form.feedback_enabled && (
          <div
            className={feedbackView.ready ? "voice-muted voice-wide" : "voice-hint voice-hint--warn voice-wide"}
            id="voice-builtin-jev-feedback-note"
          >
            {feedbackView.ready
              ? `当前自定义中转仅用于语音筛选；加工反馈将使用已配置的${feedbackView.source.includes("typesafe") ? "官方 TypeSafe" : "官方 OpenRouter"}（${feedbackView.model}）。`
              : "加工反馈只支持官方 OpenRouter / TypeSafe / 本地 Jev，当前自定义中转不用于加工反馈，触发时将退回本地规则。"}
          </div>
        )}
      </div>
      {/* n213 ⑤：选好预设只要填密钥；备注名、接口地址、模型名放进“高级”，改过默认或测试出错时自动展开 */}
      <AdvancedFold
        id="voice-builtin-jev-advanced"
        hint="备注名、接口地址、模型名称"
        autoOpen={jevAdvancedAutoOpen}
      >
        <div className="voice-form-grid">
        {(hasProfilesArray || creatingNew || Boolean(form.name)) && (
          <>
            <label>
              <span>备注名称（可选，显示在顶部下拉框）</span>
              <input
                className="text-input"
                value={form.name || ""}
                placeholder={isTypeSafeOrigin ? "如：TypeSafe 官方" : "如：OpenRouter 主号"}
                onChange={(e) => update("name", e.target.value)}
                autoComplete="off"
                id="voice-builtin-profile-label-jev"
              />
            </label>
            <label>
              <span>决策接口地址（支持 OpenRouter、TypeSafe 直连或兼容中转）</span>
              <input
                className="text-input mono"
                value={form.url ?? DEFAULT_JEV_DECISIONS_URL}
                placeholder={isTypeSafeOrigin ? TYPESAFE_SYSTEMONE_URL : DEFAULT_JEV_DECISIONS_URL}
                onChange={(e) => update("url", e.target.value)}
                spellCheck="false"
                autoComplete="off"
                id="voice-builtin-url-jev"
              />
            </label>
          </>
        )}
        <div
          className="voice-field"
          ref={comboRef}
          onBlur={(e) => {
            if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) {
              setMenuOpen(false);
            }
          }}
        >
          <div className="voice-field-head">
            <label htmlFor="voice-builtin-model-jev">Jev 模型名称</label>
            <button
              type="button"
              className="voice-link-btn"
              onMouseDown={(e) => e.preventDefault()}
              onClick={fetchModels}
              disabled={sectionBusy || remoteModels.loading}
              id="voice-builtin-fetch-models-jev"
            >
              <RefreshCw size={11} className={remoteModels.loading ? "voice-spin" : ""} />
              {remoteModels.loading ? "读取中…" : "读取模型"}
            </button>
          </div>
          <div className="voice-combo-wrap">
            <input
              className="text-input mono voice-combo-input"
              value={form.model}
              placeholder={isTypeSafeOrigin ? "如 jev-latest" : "如 typesafe/jev-1.14"}
              onChange={(e) => update("model", e.target.value)}
              onFocus={() => setMenuOpen(true)}
              onKeyDown={(e) => {
                if (e.key === "Tab" && menuOpen) {
                  setMenuOpen(false);
                  return;
                }
                if (e.key === "Escape" && menuOpen) {
                  e.preventDefault();
                  e.stopPropagation();
                  setMenuOpen(false);
                }
              }}
              id="voice-builtin-model-jev"
            />
            <button
              type="button"
              className="voice-combo-toggle"
              aria-label="展开可选 Jev 模型列表"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen((open) => !open)}
              id="voice-builtin-toggle-jev"
            >
              <ChevronDown size={14} />
            </button>
          </div>
          {menuOpen && (
            <div className="voice-combo-menu" role="listbox" aria-label="Jev 决策可选模型" id="voice-builtin-model-options-jev">
              <div className="voice-combo-meta">
                <span>{remoteModels.detail || `可选 Jev 模型（共 ${mergedOptions.length} 个，也可手填新版本）`}</span>
              </div>
              <div className="voice-combo-list">
                {mergedOptions.map((opt) => (
                  <button
                    type="button"
                    key={opt.id}
                    role="option"
                    aria-selected={opt.id === form.model}
                    className={`voice-combo-option mono${opt.id === form.model ? " is-selected" : ""}`}
                    onClick={() => {
                      update("model", opt.id);
                      setMenuOpen(false);
                    }}
                  >
                    <span className="voice-combo-id">{opt.id}</span>
                    {opt.hint && <span className="voice-combo-hint">{opt.hint}</span>}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
        </div>
      </AdvancedFold>
      {inputErr && dirty && <div className="voice-hint voice-hint--bad">{inputErr}</div>}
      {test ? (
        <div className={`voice-hint voice-hint--${test.ok ? "ok" : "bad"}`} id="voice-builtin-model-result-jev">
          <span>
            {test.ok ? "测试通过" : "测试未通过"}
            {typeof test.elapsed_ms === "number" ? ` · ${(test.elapsed_ms / 1000).toFixed(1)} s` : ""} · {test.detail}
            {test.ok && test.fingerprint !== currentFp && "（测试后密钥或模型已修改，请重新测试）"}
          </span>
        </div>
      ) : (
        <p className="voice-muted">
          {needsTest ? "改了密钥或模型时，点「测试并保存」会先测试，通过后才保存。" : "本机已配置密钥；只改加工反馈开关可直接保存，也可随时测试连接。"}
        </p>
      )}
      <SaveBar
        id="voice-builtin-model-save-jev"
        target="Jev 决策模型设置"
        dirty={dirty}
        busy={sectionBusy}
        saving={localBusy === "builtin-save-jev"}
        blocked={saveEnabled ? "" : inputErr || "先测试连接，通过后才能保存"}
        primaryOverride={
          dirty && needsTest ? (
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void runTestAndSave()}
              disabled={sectionBusy}
              id="voice-builtin-model-test-and-save-jev"
            >
              <FlaskConical size={13} /> {localBusy === "builtin-test-jev" ? "测试中…" : localBusy === "builtin-save-jev" ? "保存中…" : "测试并保存"}
            </button>
          ) : null
        }
        result={result}
        onSave={() => void save()}
        extra={
          <>
            {/* 改了密钥 / 模型时主按钮已含测试，单独的测试只在不需要先测时给 */}
            {!(dirty && needsTest) && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => void runTest()}
                disabled={sectionBusy || Boolean(inputErr)}
                id="voice-builtin-model-test-jev"
              >
                <FlaskConical size={13} /> {localBusy === "builtin-test-jev" ? "测试中…" : "测试连接"}
              </button>
            )}
            {!creatingNew && selectedProfile && (selectedProfile.id !== activeId || localOn || !baseline.voice_enabled) && !dirty && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={activateCurrentProfile}
                disabled={sectionBusy}
                id="voice-builtin-profile-activate-jev"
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
                id="voice-builtin-profile-cancel-new-jev"
              >
                取消新建
              </button>
            ) : (
              Boolean(selectedProfile || status?.jev?.key_set) && (
                <button type="button" className="btn btn-ghost" onClick={clear} disabled={sectionBusy} id="voice-builtin-model-clear-jev">
                  <Trash2 size={13} /> 删除此项
                </button>
              )
            )}
          </>
        }
      />
      {/* n213 ④：Jev 的所有设置合在这一组；细项原在“对话体验”，现在勾选即生效（不经上面的保存按钮） */}
      <AdvancedFold id="voice-builtin-jev-details" label="Jev 细项" hint="勾选后立即生效，不用点保存">
        {baseline.voice_enabled ? (
          <div className="voice-stack" id="voice-jev-suboptions">
            {unfinishedHoldSupported && (
              <label className="voice-check voice-wide">
                <input
                  type="checkbox"
                  checked={detailSettings.jev_unfinished_hold}
                  disabled={sectionBusy}
                  onChange={(e) => void applyDetail("jev_unfinished_hold", e.target.checked)}
                  id="voice-jev-unfinished"
                />
                <span title="停顿想词时单次最多多等 1.2 秒，并提前缓存本句路由。">半截话不抢话</span>
              </label>
            )}
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.read_only_shortcuts && detailSettings.jev_fast_route}
                disabled={sectionBusy || !detailSettings.read_only_shortcuts}
                onChange={(e) => void applyDetail("jev_fast_route", e.target.checked)}
                id="voice-jev-fast-route"
              />
              <span>口语问状态也直接回答{detailSettings.read_only_shortcuts ? "" : "（需先在“对话体验”里开启快捷查询）"}</span>
            </label>
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.jev_tool_prune}
                disabled={sectionBusy}
                onChange={(e) => void applyDetail("jev_tool_prune", e.target.checked)}
                id="voice-jev-tool-prune"
              />
              <span title="内置与扩展工具收拢为 6 个工具组按需挂载；日常闲聊不带工具进大模型，缩短首字延迟。">只给大模型带用得上的工具</span>
            </label>
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.jev_memory_filter}
                disabled={sectionBusy}
                onChange={(e) => void applyDetail("jev_memory_filter", e.target.checked)}
                id="voice-jev-memory-filter"
              />
              <span>剔除字面相近但无关的长期记忆</span>
            </label>
            {detailResult && (
              <span className={detailResult.ok ? "voice-ok" : "voice-bad"} role={detailResult.ok ? "status" : "alert"} id="voice-jev-detail-result">
                {detailResult.ok ? "✓ " : ""}
                {detailResult.text}
              </span>
            )}
          </div>
        ) : (
          <p className="voice-muted" id="voice-jev-off-note">在本页顶部链路栏第 3 栏开启 Jev 后，这里会出现它的细项。</p>
        )}
      </AdvancedFold>
    </VoiceGroup>
  );
}

export { BuiltinJevGroup };
