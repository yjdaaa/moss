import React, { useEffect, useRef, useState } from "react";
import { FlaskConical, Plus, Trash2 } from "lucide-react";
import { showConfirm } from "../appDialog.js";
import { voiceApi } from "../voiceApi.js";
import {
  CLOUD_VENDOR_PRESETS,
  activeVendorPresetId,
  cleanUrlInput,
  formDirty,
  formatBytes,
  formatCloudProfileLabel,
  generateProfileId,
  savedNoteText,
  visionSource,
  visionSourcePatch,
  visionRuntimeText,
} from "../voiceState.js";
import { SaveBar, VoiceGroup, focusVoiceGroup } from "./VoiceLayout.jsx";

const defaults = { enabled: false, url: "", model: "", use_dialog_llm: false, keep_in_history: false, local_model: "", active_profile: "" };

export default function VoiceVisionCard() {
  const [saved, setSaved] = useState(defaults);
  const [config, setConfig] = useState(defaults);
  const [profiles, setProfiles] = useState([]);
  const [editingId, setEditingId] = useState("default");
  const [creatingNew, setCreatingNew] = useState(false);
  const [profileName, setProfileName] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [hasKey, setHasKey] = useState(false);
  const [ready, setReady] = useState(false);
  const [dialog, setDialog] = useState({ configured: false, url: "", model: "" });
  const [colabOverride, setColabOverride] = useState({ active: false, url: "", model: "" });
  const [localModels, setLocalModels] = useState([]);
  const [runtime, setRuntime] = useState(null);
  const [clearKey, setClearKey] = useState(false);
  const [keyValue, setKeyValue] = useState("");
  const [chosenPresetId, setChosenPresetId] = useState("");
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);
  const [testResult, setTestResult] = useState(null);
  const lastPresetSnapshotRef = useRef("");

  const selectedProfile = !creatingNew ? profiles.find((p) => p.id === editingId) || null : null;
  const effectiveHasKey = creatingNew ? false : selectedProfile ? Boolean(selectedProfile.key_set) : hasKey;
  const trimmedKey = keyValue.trim();
  const effectiveKeyAction = trimmedKey ? "set" : clearKey && effectiveHasKey && !creatingNew ? "clear" : "keep";
  const keyModified = effectiveKeyAction !== "keep";
  const baselineConfig = {
    ...saved,
    url: creatingNew ? "" : selectedProfile ? selectedProfile.url || "" : saved.url || "",
    model: creatingNew ? "" : selectedProfile ? selectedProfile.model || "" : saved.model || "",
  };
  const baselineProfileName = creatingNew ? "" : selectedProfile?.name || "";
  const formModified =
    loaded &&
    (formDirty(baselineConfig, config) ||
      profileName.trim() !== baselineProfileName.trim() ||
      keyModified);
  const hasUnsavedProfileInput =
    loaded &&
    (profileName.trim() !== baselineProfileName.trim() ||
      String(config.url || "").trim() !== String(baselineConfig.url || "").trim() ||
      String(config.model || "").trim() !== String(baselineConfig.model || "").trim() ||
      keyModified);
  const dirty = loaded && (creatingNew || formModified);

  const apply = (state, opts = {}) => {
    const nextProfiles = Array.isArray(state.profiles) ? state.profiles : [];
    const activePid = state.active_id || state.active_profile || nextProfiles[0]?.id || "";
    const activeProf = nextProfiles.find((p) => p.id === activePid) || nextProfiles[0] || null;
    const targetEditPid =
      opts.preserveEditingId && nextProfiles.some((p) => p.id === opts.preserveEditingId)
        ? opts.preserveEditingId
        : activePid || "default";
    const editProf = nextProfiles.find((p) => p.id === targetEditPid) || activeProf;
    const rawSettings = state.settings || {};
    const { profiles: _ignoredProfiles, ...cleanSettings } = rawSettings;
    const nextSaved = {
      ...defaults,
      ...cleanSettings,
      active_profile: activePid || cleanSettings.active_profile || "",
    };
    const nextConfig = {
      ...nextSaved,
      url: editProf ? editProf.url || "" : nextSaved.url || "",
      model: editProf ? editProf.model || "" : nextSaved.model || "",
    };
    setProfiles(nextProfiles);
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(targetEditPid);
    setProfileName(editProf?.name || "");
    setSaved(nextSaved);
    setConfig(nextConfig);
    setHasKey(activeProf ? Boolean(activeProf.key_set) : Boolean(state.key_configured));
    setReady(!!state.ready);
    setDialog(state.dialog_llm || { configured: false, url: "", model: "" });
    setColabOverride(state.colab_override || { active: false, url: "", model: "" });
    setLocalModels(Array.isArray(state.local_models) ? state.local_models : []);
    setRuntime(state.local_runtime || null);
    setClearKey(false);
    setKeyValue("");
    setLoaded(true);
  };
  useEffect(() => {
    let mounted = true;
    voiceApi.visionStatus().then((state) => { if (mounted) apply(state); }).catch((e) => { if (mounted) setLoadError(e.message); });
    return () => { mounted = false; };
  }, []);
  // 本地视觉模型加载中时每 2 秒刷新一次运行状态（只更新状态，不覆盖正在编辑的表单；单飞 + 卸载清理 + 显式报错）
  useEffect(() => {
    if (runtime?.state !== "starting") return undefined;
    let alive = true;
    let inFlight = false;
    const timer = setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      voiceApi.visionStatus().then((state) => {
        if (!alive) return;
        setLoadError("");
        setRuntime(state.local_runtime || null);
        setReady(!!state.ready);
      }).catch((e) => {
        if (alive) setLoadError(e?.message || "刷新本地视觉模型状态失败");
      }).finally(() => {
        inFlight = false;
      });
    }, 2000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [runtime?.state]);
  const source = visionSource(config, profiles, creatingNew);
  const isCloudSource = source === "cloud" || source.startsWith("cloud:");
  const presetsDisabledAtLimit = !creatingNew && Boolean(selectedProfile) && profiles.length >= 16;
  const localPicked = localModels.find((item) => item.id === config.local_model);
  const update = (field, value) => {
    const nextVal = field === "url" ? cleanUrlInput(value) : value;
    if (field === "url" && chosenPresetId && chosenPresetId !== "custom") {
      setChosenPresetId("");
    }
    setConfig((current) => ({ ...current, [field]: nextVal }));
    setResult(null);
  };

  const confirmDiscard = () =>
    showConfirm("有未保存的改动，切换后会丢弃，继续吗？", {
      title: "丢弃未保存的改动？",
      tone: "warning",
      confirmText: "继续",
    });

  const applySelectedVisionProfile = (prof, switchActive = false) => {
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(prof.id);
    setProfileName(prof.name || "");
    setConfig((current) => ({
      ...current,
      ...(switchActive ? { use_dialog_llm: false, local_model: "", active_profile: prof.id } : {}),
      url: prof.url || "",
      model: prof.model || "",
    }));
    setClearKey(false);
    setKeyValue("");
    setResult(null);
    setTestResult(null);
  };

  const selectVisionProfile = async (prof) => {
    if (!creatingNew && prof.id === editingId && isCloudSource) return;
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    applySelectedVisionProfile(prof, false);
  };

  const startNewVisionProfile = async () => {
    if (profiles.length >= 16) return;
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const nextId = profiles.length === 0 ? "default" : generateProfileId("vis");
    setCreatingNew(profiles.length > 0);
    setEditingId(nextId);
    setProfileName("");
    setConfig((current) => ({
      ...current,
      use_dialog_llm: false,
      local_model: "",
      url: "",
      model: "",
    }));
    setClearKey(false);
    setKeyValue("");
    setResult(null);
    setTestResult(null);
  };

  const cancelNewVisionProfile = () => {
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const fallback = profiles.find((p) => p.id === (config.active_profile || saved.active_profile)) || profiles[0];
    if (fallback) {
      applySelectedVisionProfile(fallback, false);
    } else {
      setCreatingNew(false);
      setClearKey(false);
      setKeyValue("");
    }
  };

  const applyVisionPreset = async (preset) => {
    if (presetsDisabledAtLimit) return;
    const currentPresetSnap = JSON.stringify({
      name: profileName,
      url: config.url,
      model: config.model,
      clearKey,
      keyValue,
    });
    const untouchedPreset =
      Boolean(lastPresetSnapshotRef.current) && currentPresetSnap === lastPresetSnapshotRef.current;
    if (hasUnsavedProfileInput && !untouchedPreset && !(await confirmDiscard())) return;
    const isCustom = preset.id === "custom";
    let targetPid = editingId || "default";
    if (!creatingNew && selectedProfile) {
      targetPid = generateProfileId("vis");
      setCreatingNew(true);
      setEditingId(targetPid);
    }
    setChosenPresetId(preset.id);
    setClearKey(false);
    setKeyValue("");
    const nextName = isCustom ? "" : preset.name || "";
    const nextUrl = isCustom ? "" : preset.url || "";
    const nextModel = preset.model || "";
    lastPresetSnapshotRef.current = JSON.stringify({
      name: nextName,
      url: nextUrl,
      model: nextModel,
      clearKey: false,
      keyValue: "",
    });
    setProfileName(nextName);
    setConfig((current) => ({
      ...current,
      use_dialog_llm: false,
      local_model: "",
      url: nextUrl,
      model: nextModel,
    }));
    setResult(null);
    setTestResult(null);
  };

  const handleSourceSelectChange = async (val) => {
    if (val === "cloud:__new__") {
      await startNewVisionProfile();
      return;
    }
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    if (val.startsWith("cloud:")) {
      const pid = val.slice("cloud:".length);
      const chosen = profiles.find((p) => p.id === pid);
      if (chosen) {
        applySelectedVisionProfile(chosen, true);
        return;
      }
    }
    const fallbackProf = profiles.find((p) => p.id === saved.active_profile) || profiles[0] || null;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(fallbackProf?.id || "default");
    setProfileName(fallbackProf?.name || "");
    setClearKey(false);
    setKeyValue("");
    setConfig((current) => ({
      ...current,
      active_profile: saved.active_profile || "",
      url: fallbackProf?.url || saved.url || "",
      model: fallbackProf?.model || saved.model || "",
      ...visionSourcePatch(val, current, localModels, profiles),
    }));
    setResult(null);
    setTestResult(null);
  };

  const save = async () => {
    // 选了“清除密钥”且已有密钥：保存时才真正删，先确认
    if (effectiveKeyAction === "clear") {
      const name = profileName.trim() || selectedProfile?.name || "当前视觉模型";
      if (!(await showConfirm(
        `保存后将删除「${name}」已保存的 API 密钥，不能恢复；看图功能在重新填写密钥前不可用。`,
        { title: "清除密钥？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "清除密钥并保存" },
      ))) return false;
    }
    setBusy(true);
    const targetPid = editingId || config.active_profile || "default";
    const sourceSwitchedToCloud =
      isCloudSource &&
      Boolean(config.active_profile) &&
      (config.active_profile !== saved.active_profile || saved.use_dialog_llm || Boolean(saved.local_model));
    const explicitActive =
      isCloudSource && (creatingNew || profiles.length === 0)
        ? targetPid
        : sourceSwitchedToCloud
          ? config.active_profile
          : "";
    try {
      const settingsPayload = { ...config };
      delete settingsPayload.active_profile;
      const req = {
        settings: settingsPayload,
        key: { action: effectiveKeyAction, value: effectiveKeyAction === "set" ? trimmedKey : "" },
      };
      if (isCloudSource && (profiles.length > 0 || creatingNew || profileName.trim())) {
        req.profile_id = targetPid;
        req.name = profileName.trim();
      }
      if (explicitActive) {
        req.active_profile = explicitActive;
      }
      await voiceApi.visionSave(req);
    } catch (e) {
      setResult({ ok: false, text: `保存失败：${e.message || "保存失败"}` });
      setBusy(false);
      return false;
    }
    let effect = "设备下次连接时生效";
    try {
      apply(await voiceApi.visionStatus(), {
        preserveEditingId: isCloudSource ? explicitActive || targetPid : null,
      });
    } catch (e) {
      // 已经保存成功，只是读回状态失败：按提交的内容记为已保存，不能报“保存失败”
      setSaved((prev) => ({
        ...config,
        active_profile: explicitActive || prev.active_profile,
      }));
      setChosenPresetId("");
      setCreatingNew(false);
      setHasKey(effectiveKeyAction === "set" || (effectiveKeyAction === "keep" && effectiveHasKey));
      setClearKey(false);
      setKeyValue("");
      effect += ` · 读取最新状态失败：${e.message || "未知错误"}`;
    }
    setResult({ ok: true, text: savedNoteText("视觉设置", effect) });
    setBusy(false);
    return true;
  };

  // n213 ⑤：一个主按钮完成“存好再试一次”。看图测试由桌面端按已保存的设置发起（不接收未保存的草稿），
  // 所以顺序是先保存、再测试；测试没过时设置已经存下，结果里写明，不假装没存。
  const saveAndTest = async () => {
    const wantTest = config.enabled;
    const ok = await save();
    if (ok && wantTest) await test();
  };

  const deleteCurrentProfile = async () => {
    if (!selectedProfile) return;
    const labelName = formatCloudProfileLabel(selectedProfile, "vision");
    const ok = await showConfirm(
      profiles.length > 1
        ? `删除已保存的视觉供应商“${labelName}”及其本机密钥？其余 ${profiles.length - 1} 套云端视觉配置会保留。`
        : `删除视觉供应商“${labelName}”及其本机密钥？`,
      { title: "删除视觉供应商", tone: "warning", danger: true, confirmText: "删除" },
    );
    if (!ok) return;
    setBusy(true);
    setResult(null);
    try {
      const nextState = await voiceApi.visionSave({ delete_profile_id: selectedProfile.id });
      apply(nextState);
      setResult({ ok: true, text: `已删除视觉供应商“${labelName}”` });
    } catch (e) {
      setResult({ ok: false, text: `删除失败：${e.message || "删除失败"}` });
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const outcome = await voiceApi.visionTest();
      setTestResult({ ok: true, text: `测试通过（${outcome.elapsed_ms} ms）：${outcome.preview || "已返回结果"}` });
    } catch (e) {
      setTestResult({ ok: false, text: e.message || "视觉模型连接失败" });
    } finally {
      setTesting(false);
    }
  };
  const savedSource = visionSource(saved, profiles, false);
  const savedLocalLabel = localModels.find((item) => item.id === saved.local_model)?.label || saved.local_model;
  const activeSavedProf = profiles.find((p) => p.id === saved.active_profile) || profiles[0] || null;
  const multiSuffix = profiles.length > 1 ? `（已存 ${profiles.length} 套）` : "";
  const summary = loadError
    ? "读取失败"
    : !loaded
      ? "读取中…"
      : colabOverride.active
        ? `Colab T4 联动接管中 · ${colabOverride.model || "qwen3-vl-8b"}`
        : !saved.enabled
          ? "未开启"
          : savedSource === "dialog"
            ? `已开启 · 对话模型 ${dialog.model || "未配置"}`
            : savedSource === "local"
              ? `已开启 · 本地 ${savedLocalLabel}`
              : activeSavedProf && (activeSavedProf.name || profiles.length > 1)
                ? `已开启 · ${formatCloudProfileLabel(activeSavedProf, "vision")}${multiSuffix}`
                : `已开启 · ${saved.model || "未填模型"}`;
  return (
    <VoiceGroup
      id="vision"
      title="视觉理解"
      label="语音视觉模型"
      summary={summary}
      tone={colabOverride.active || saved.enabled ? "ok" : undefined}
      persistFold={false}
      actionLabel={profiles.length > 0 || saved.enabled ? "新增 / 修改" : "去配置"}
      dirty={dirty}
    >
      <p className="voice-muted">默认关闭。开启后允许小智拍照请模型解释，不会自动开摄像头，结果也不能控制机器；选云端或对话模型时会上传照片，选本地模型仅在本机处理。</p>
      {colabOverride.active && (
        <div className="voice-hint voice-hint--ok voice-inline" role="status" id="voice-vision-colab-override">
          <span>当前已开启「本地模型 › Colab T4 专属联动」，摄像头看图临时由 Colab 多模态模型（{colabOverride.model || "qwen3-vl-8b"}）接管；关闭该开关后立即恢复下方的视觉设置。</span>
          <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}>
            去联动开关
          </button>
        </div>
      )}
      {loadError && <div className="voice-hint voice-hint--bad" role="alert">{loadError}</div>}
      <div className="voice-form-grid">
        <label className="voice-check voice-wide">
          <input type="checkbox" checked={config.enabled} disabled={busy || testing} onChange={(e) => update("enabled", e.target.checked)} id="voice-vision-enabled" />
          <span>启用视觉理解</span>
        </label>
        <label className="voice-wide">
          <span>看图用哪个模型</span>
          <select
            className="text-input"
            value={source}
            disabled={busy || testing}
            onChange={(e) => void handleSourceSelectChange(e.target.value)}
            id="voice-vision-source"
          >
            <option value="local">本地视觉模型（断网可用，照片不出电脑）</option>
            {profiles.length > 0 ? (
              <>
                {profiles.map((prof) => (
                  <option key={prof.id} value={`cloud:${prof.id}`}>
                    云端 · {formatCloudProfileLabel(prof, "vision")}
                  </option>
                ))}
                {profiles.length < 16 && <option value="cloud:__new__">+ 新增云端视觉供应商…</option>}
              </>
            ) : (
              <option value="cloud">云端视觉模型（填地址与密钥）</option>
            )}
            <option value="dialog">当前对话大模型（需支持看图）</option>
          </select>
        </label>
        {source === "local" && (
          <>
            <label className="voice-wide">
              <span>本地视觉模型</span>
              <select className="text-input" value={config.local_model} disabled={busy || testing} onChange={(e) => update("local_model", e.target.value)} id="voice-vision-local-model">
                {localModels.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.label}（{formatBytes(item.size)}{item.installed ? "" : "，未下载"}）
                  </option>
                ))}
              </select>
            </label>
            {localPicked && !localPicked.installed ? (
              <div className="voice-hint voice-hint--bad voice-wide voice-inline" role="status" id="voice-vision-local-missing">
                <span>{localPicked.label} 还没下载：先到“本地模型”的“视觉理解”里下载，再回来保存。</span>
                <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("local-models", "voice-local-group-vision")} id="voice-vision-local-goto">
                  去下载
                </button>
              </div>
            ) : (
              runtime && saved.local_model === config.local_model && saved.enabled && (
                <div className={`voice-hint voice-wide voice-hint--${runtime.state === "failed" ? "bad" : runtime.state === "ready" ? "ok" : ""}`} role="status" id="voice-vision-local-runtime">
                  {visionRuntimeText(runtime)}
                </div>
              )
            )}
          </>
        )}
        {source === "dialog" && (
          <div className={`voice-hint voice-wide voice-hint--${dialog.configured ? "ok" : "bad"}`} role="status">
            {dialog.configured
              ? `照片会发给当前对话模型 ${dialog.model}（${dialog.url}）。`
              : "还没有可用的对话模型：请先在“模型”里填好 OpenAI 兼容地址与模型名并保存密钥。"}
          </div>
        )}
        <label className="voice-check voice-wide">
          <input type="checkbox" checked={config.keep_in_history} disabled={busy || testing || !config.enabled} onChange={(e) => update("keep_in_history", e.target.checked)} id="voice-vision-keep-image" />
          <span>把照片留在对话上下文里（后续追问会重发此图，需对话模型支持看图{source === "local" ? "" : "，会增加费用"}）</span>
        </label>
        {isCloudSource && (
          <>
            {(profiles.length > 0 || creatingNew) && (
              <div className="voice-profile-bar voice-wide" id="voice-vision-profile-bar" role="tablist" aria-label="已保存的云端视觉供应商">
                {profiles.map((prof) => {
                  const isSelected = !creatingNew && prof.id === editingId;
                  const isCurrent = prof.id === (saved.active_profile || profiles[0]?.id) && savedSource.startsWith("cloud");
                  return (
                    <button
                      type="button"
                      role="tab"
                      aria-selected={isSelected}
                      key={prof.id}
                      className={`voice-profile-pill${isSelected ? " is-selected" : ""}${isCurrent ? " is-current" : ""}`}
                      disabled={busy || testing}
                      onClick={() => void selectVisionProfile(prof)}
                      id={`voice-vision-profile-item-${prof.id}`}
                    >
                      <span>{formatCloudProfileLabel(prof, "vision")}</span>
                      {isCurrent && <small className="voice-profile-badge">使用中</small>}
                    </button>
                  );
                })}
                {creatingNew ? (
                  <span className="voice-profile-pill is-selected" id="voice-vision-profile-new-tag">
                    新建供应商
                  </span>
                ) : (
                  profiles.length < 16 && (
                    <button
                      type="button"
                      className="voice-profile-pill voice-profile-pill--add"
                      disabled={busy || testing}
                      onClick={() => void startNewVisionProfile()}
                      id="voice-vision-profile-add"
                    >
                      <Plus size={12} /> 新增供应商
                    </button>
                  )
                )}
              </div>
            )}
            <div className="voice-preset-row voice-wide" id="voice-vision-vendor-presets">
              <span className="voice-preset-label">常用厂商：</span>
              {(() => {
                const activePresetId = activeVendorPresetId("vision", config, chosenPresetId);
                return CLOUD_VENDOR_PRESETS.vision.map((preset) => {
                  const isPresetActive = activePresetId === preset.id;
                  return (
                    <button
                      type="button"
                      key={preset.id}
                      className={`voice-preset-chip${isPresetActive ? " is-active" : ""}`}
                      disabled={busy || testing || presetsDisabledAtLimit}
                      title={presetsDisabledAtLimit ? "最多 16 个，先删一个" : undefined}
                      onClick={() => void applyVisionPreset(preset)}
                      id={`voice-vision-preset-${preset.id}`}
                    >
                      {preset.label}
                    </button>
                  );
                });
              })()}
              {presetsDisabledAtLimit && <span className="voice-muted">最多 16 个，先删一个</span>}
            </div>
            <div className="voice-field voice-wide">
              <div className="voice-field-head">
                <label htmlFor="voice-vision-key-input">
                  API Key（{effectiveKeyAction === "clear" ? "保存后清除" : effectiveHasKey ? "已保存，留空不修改" : "未设置"}）
                </label>
                {effectiveHasKey && !creatingNew && (
                  <button
                    type="button"
                    className="voice-link-btn"
                    disabled={busy || testing}
                    onClick={() => {
                      setClearKey((prev) => !prev);
                      setKeyValue("");
                      setResult(null);
                    }}
                    id="voice-vision-key-clear-toggle"
                  >
                    {clearKey && !trimmedKey ? "保留原密钥" : "清除已存密钥"}
                  </button>
                )}
              </div>
              <input
                className="text-input"
                aria-label="新的视觉模型 API 密钥"
                type="password"
                autoComplete="new-password"
                value={keyValue}
                placeholder={
                  clearKey && !trimmedKey
                    ? "保存后将清除已保存密钥（直接输入新密钥可替换）"
                    : effectiveHasKey
                      ? "已保存密钥（留空表示不修改）"
                      : "填写视觉模型 API Key"
                }
                disabled={busy || testing}
                onChange={(e) => {
                  const nextVal = e.target.value;
                  setKeyValue(nextVal);
                  if (nextVal.trim()) setClearKey(false);
                  setResult(null);
                }}
                id="voice-vision-key-input"
              />
            </div>
            <label>
              <span>模型地址（OpenAI 兼容）</span>
              <input className="text-input mono" value={config.url} disabled={busy || testing} placeholder="https://example.com/v1" onChange={(e) => update("url", e.target.value)} id="voice-vision-url" />
            </label>
            <label>
              <span>视觉模型名称</span>
              <input className="text-input mono" value={config.model} disabled={busy || testing} placeholder="视觉模型 ID" onChange={(e) => update("model", e.target.value)} id="voice-vision-model" />
            </label>
            <label className="voice-wide">
              <span>备注名称（可选，显示在上方看图来源下拉框）</span>
              <input
                className="text-input"
                value={profileName}
                disabled={busy || testing}
                placeholder="如：百炼视觉"
                onChange={(e) => {
                  setProfileName(e.target.value);
                  setResult(null);
                }}
                id="voice-vision-profile-label"
              />
            </label>
          </>
        )}
      </div>
      {testResult && <div className={`voice-hint voice-hint--${testResult.ok ? "ok" : "bad"}`} role={testResult.ok ? "status" : "alert"}>{testResult.text}</div>}
      <SaveBar
        id="voice-vision-save"
        target="视觉设置"
        dirty={dirty}
        busy={busy || testing}
        saving={busy}
        saveLabel={testing ? "测试中…" : config.enabled ? "保存并测试" : ""}
        result={result}
        onSave={() => void saveAndTest()}
        extra={
          <>
            {/* 改过内容时主按钮已含测试；没改动时才单独给「测试模型」 */}
            {!dirty && (
              <button type="button" className="btn btn-ghost" disabled={busy || testing || !ready} onClick={test} title="只发送程序生成的小图，不调用摄像头">
                <FlaskConical size={13} /> {testing ? "测试中…" : "测试模型"}
              </button>
            )}
            {isCloudSource && creatingNew && profiles.length > 0 ? (
              <button type="button" className="btn btn-ghost" disabled={busy || testing} onClick={cancelNewVisionProfile} id="voice-vision-cancel-new">
                取消新建
              </button>
            ) : (
              isCloudSource &&
              selectedProfile && (
                <button type="button" className="btn btn-ghost" disabled={busy || testing} onClick={deleteCurrentProfile} id="voice-vision-profile-delete">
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
