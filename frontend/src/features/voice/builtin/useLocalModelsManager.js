// 本地模型与磁盘业务逻辑钩子（按模型独立加锁下载/取消/删除、一键启用、云端兜底、音色保存与附加插件切换）。
import { useEffect, useMemo, useState } from "react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { focusVoiceGroup, setVoiceGroupOpen } from "../../../ui/VoiceLayout.jsx";
import {
  LOCAL_MODEL_KEYS,
  COLAB_TTS_LOCKED_TEXT,
  builtinSourceSwitchPatch,
  canonicalLocalJevModel,
  formDirty,
  isAudioCppTtsModel,
  layaSetupView,
  localAddonPrereqNote,
  localGroupPatch,
  localJevRuntimeView,
  localModelDeleteText,
  localModelGroups,
  localModelLayout,
  localModelSettingsError,
  localModelView,
  localSettingsForm,
  managedCloneActive,
  recommendedInstallView,
  resolveFallbackTtsModel,
  selectLocalModel,
  selectedVoices,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import {
  LOCAL_MORE_REVEAL_EVENT,
  consumeLocalMoreReveal,
  restartEffect,
} from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";

export const DISK_KIND_META = [
  { key: "vad", label: "判停" },
  { key: "asr", label: "识别" },
  { key: "jev", label: "Jev" },
  { key: "tts", label: "合成" },
  { key: "vision", label: "视觉" },
  { key: "addon", label: "附加插件" },
];

export const FILTER_CHIPS = [
  { key: "all", label: "全部" },
  { key: "vad", label: "判停" },
  { key: "asr", label: "识别" },
  { key: "jev", label: "Jev" },
  { key: "tts", label: "合成" },
  { key: "vision", label: "视觉" },
  { key: "addon", label: "附加插件" },
];

export function bucketKind(kind) {
  if (kind === "kws" || kind === "speaker") return "addon";
  return kind;
}

export function kindLabel(kind) {
  switch (kind) {
    case "vad": return "判停";
    case "asr": return "识别";
    case "jev": return "Jev";
    case "tts": return "合成";
    case "vision": return "视觉";
    case "kws": return "命令词抗噪";
    case "speaker": return "声纹";
    default: return kind || "其他";
  }
}

export function useLocalModelsManager(builtin) {
  const { busy } = builtin;
  const [pending, setPending] = useState({});
  const [kindFilter, setKindFilter] = useState("all");
  const [availRevealSeq, setAvailRevealSeq] = useState(() => (consumeLocalMoreReveal() ? 1 : 0));
  const [footerEditorOpen, setFooterEditorOpen] = useState(false);
  const [vadNote, setVadNote] = useState(null);
  const [vadInFlightPrev, setVadInFlightPrev] = useState(null);
  const [ttsVoicesModalModel, setTtsVoicesModalModel] = useState(null);

  useEffect(() => {
    const reveal = () => {
      consumeLocalMoreReveal();
      setKindFilter("all");
      setAvailRevealSeq((n) => n + 1);
    };
    globalThis.addEventListener?.(LOCAL_MORE_REVEAL_EVENT, reveal);
    return () => globalThis.removeEventListener?.(LOCAL_MORE_REVEAL_EVENT, reveal);
  }, []);

  const modelLocked = (id) => Boolean(busy) || Boolean(pending[id]);
  const modelAct = async (id, label, action) => {
    setPending((prev) => ({ ...prev, [id]: label }));
    try {
      const next = await action();
      if (next) builtin.setStatus(next);
      return next;
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: `${label}失败`, tone: "error" });
      return null;
    } finally {
      setPending((prev) => {
        const rest = { ...prev };
        delete rest[id];
        return rest;
      });
    }
  };

  const group = useLocalGroup(builtin, LOCAL_MODEL_KEYS, localModelSettingsError);
  const { local, models, baseline, draft: form, setDraft, update, dirty, error, result, setResult } = group;
  const groups = localModelGroups(models);
  const voices = selectedVoices(form, models);
  const fallbackTtsModel = resolveFallbackTtsModel(form, models, local);
  const colabActive = Boolean(local.colab?.active);

  const managedModels = useMemo(() => models.filter((m) => m && m.kind !== "font"), [models]);
  const installedModels = useMemo(() => managedModels.filter((m) => Boolean(m.installed)), [managedModels]);
  const totalInstalledBytes = useMemo(
    () => installedModels.reduce((sum, m) => sum + (Number(m.size) || 0), 0),
    [installedModels],
  );

  const diskSegments = useMemo(() => {
    if (totalInstalledBytes <= 0) return [];
    return DISK_KIND_META.map((meta) => {
      const bytes = installedModels
        .filter((m) => bucketKind(m.kind) === meta.key)
        .reduce((sum, m) => sum + (Number(m.size) || 0), 0);
      return { ...meta, bytes };
    }).filter((seg) => seg.bytes > 0);
  }, [installedModels, totalInstalledBytes]);

  const hwAccelText = useMemo(() => {
    if (local.onejev_env?.accelerator_label) return local.onejev_env.accelerator_label;
    if (local.audiocpp_env?.accelerator_label) return local.audiocpp_env.accelerator_label;
    if (local.laya_env?.accelerator === "mps") return "Apple Metal 硬件加速";
    if (local.laya_env?.cuda_found) return "CUDA 显卡加速";
    return "本机离线推理";
  }, [local.onejev_env, local.audiocpp_env, local.laya_env]);

  const remove = async (model) => {
    if (
      !(await showConfirm(localModelDeleteText(model, models, local, baseline), {
        title: "删除模型？",
        tone: "warning",
        danger: true,
        defaultFocus: "cancel",
        confirmText: "删除模型",
      }))
    ) return;
    await modelAct(model.id, "删除模型", () => voiceApi.localDelete(model.id));
  };

  const saveVoice = async (targetModelId, speakerId, speakerItem = null) => {
    builtin.setBusy("local-save-本地合成音色");
    try {
      const next = await voiceApi.localSave({ tts_model: targetModelId, tts_speaker: Number(speakerId) });
      builtin.setStatus(next);
      const saved = localSettingsForm(next?.local?.settings);
      setDraft((prev) => ({ ...prev, tts_model: saved.tts_model, tts_speaker: saved.tts_speaker }));
      const name = speakerItem ? ` ${speakerItem.name || ""}${speakerItem.gender_label ? `（${speakerItem.gender_label}）` : ""}` : "";
      const usingLocal = Boolean(next?.local?.settings?.tts) && !managedCloneActive(next);
      const text = `已选用音色 #${speakerId}${name} · ${usingLocal ? restartEffect(next) : "顶部语音合成现在没用本机模型，要用请到上方选用"}`;
      setResult({ ok: true, text });
      return text;
    } finally {
      builtin.setBusy("");
    }
  };

  const pickSpeaker = async (value) => {
    const speaker = Number(value);
    if (!Number.isInteger(speaker) || speaker < 0 || (voices && speaker > voices.max)) {
      setResult({ ok: false, text: `音色编号要填 0 ~ ${voices?.max ?? 0} 的整数` });
      setDraft((prev) => ({ ...prev, tts_speaker: String(baseline.tts_speaker ?? "") }));
      return;
    }
    if (speaker === Number(baseline.tts_speaker) && form.tts_model === baseline.tts_model) return;
    setDraft((prev) => ({ ...prev, tts_speaker: String(speaker) }));
    try {
      await saveVoice(form.tts_model, speaker);
    } catch (e) {
      setDraft((prev) => ({ ...prev, tts_speaker: String(baseline.tts_speaker ?? "") }));
      setResult({ ok: false, text: `选用音色失败：${voiceErrorText(e)}` });
    }
  };

  const pickFallbackTts = async (model) => {
    const nextDraft = selectLocalModel(form, models, "tts", model.id);
    setDraft(nextDraft);
    builtin.setBusy("local-save-云端兜底合成模型");
    try {
      const next = await voiceApi.localSave(localGroupPatch(baseline, nextDraft, LOCAL_MODEL_KEYS));
      const nextForm = localSettingsForm(next.local?.settings);
      builtin.setStatus(next);
      setDraft(nextForm);
      setResult({ ok: true, text: `已将“${model.label}”设为云端 TTS 异常时的优先兜底模型 · ${restartEffect(next)}` });
    } catch (e) {
      setResult({ ok: false, text: `设置兜底模型失败：${voiceErrorText(e)}` });
    } finally {
      builtin.setBusy("");
    }
  };

  const activateLocalModel = async (model) => {
    if (model.kind === "tts" && isAudioCppTtsModel(model)) {
      focusVoiceGroup("managed-clone", "voice-group-managed-clone");
      return;
    }
    if (model.kind === "vision") {
      focusVoiceGroup("vision", "voice-group-vision");
      return;
    }
    if (model.kind === "tts" && builtin.status?.local?.colab?.active) {
      setResult({ ok: false, text: COLAB_TTS_LOCKED_TEXT });
      return;
    }
    const patch = builtinSourceSwitchPatch(builtin.status, model.kind, `local:${model.id}`);
    if (!patch) return;
    builtin.setBusy(`local-activate-${model.id}`);
    try {
      const next = await voiceApi.localSave(patch);
      builtin.setStatus(next);
      const savedForm = localSettingsForm(next?.local?.settings);
      setDraft((prev) => {
        if (!prev) return savedForm;
        const merged = { ...prev };
        for (const key of Object.keys(patch)) merged[key] = savedForm[key];
        return merged;
      });
      setResult({ ok: true, text: `已启用「${model.label}」 · ${restartEffect(next)}` });
    } catch (e) {
      setResult({ ok: false, text: `切换失败：${voiceErrorText(e)}` });
    } finally {
      builtin.setBusy("");
    }
  };

  const handleDownloadModel = async (model) => {
    if (model.kind === "jev") {
      setPending((prev) => ({ ...prev, [model.id]: "下载模型" }));
      try {
        const next = await voiceApi.localDownload(model.id);
        if (next) builtin.setStatus(next);
      } catch (err) {
        if (err?.code === "laya_env_missing") {
          setPending((prev) => { const rest = { ...prev }; delete rest[model.id]; return rest; });
          const go = await showConfirm(
            `${err.message}\n\n是否仍要先只下载模型权重文件？装好 Python 后再点“准备运行环境”。`,
            { title: "无法自动准备 Laya 运行环境", tone: "warning", confirmText: "仍然下载", cancelText: "取消" },
          );
          if (!go) return;
          await modelAct(model.id, "下载模型", () => voiceApi.localDownload(`${model.id}:force`));
          return;
        }
        await showAlert(voiceErrorText(err), { title: "下载模型失败", tone: "error" });
      } finally {
        setPending((prev) => { const rest = { ...prev }; delete rest[model.id]; return rest; });
      }
      return;
    }
    await modelAct(model.id, "下载模型", () => voiceApi.localDownload(model.id));
  };

  const saveVadPatch = async (patch, busyKey, scope, buildNote) => {
    if (busy) return;
    const prevValues = Object.fromEntries(Object.keys(patch).map((key) => [key, form[key]]));
    setVadInFlightPrev(prevValues);
    setDraft((prev) => ({ ...prev, ...patch }));
    builtin.setBusy(busyKey);
    setVadNote(null);
    try {
      const next = await voiceApi.localSave(patch);
      const savedForm = localSettingsForm(next?.local?.settings);
      const nextModels = Array.isArray(next?.local?.models) ? next.local.models : models;
      builtin.setStatus(next);
      setDraft((prev) => {
        if (!prev) return savedForm;
        const merged = { ...prev };
        for (const key of Object.keys(patch)) merged[key] = savedForm[key];
        return merged;
      });
      const built = buildNote(next, savedForm, nextModels);
      const noteObj = typeof built === "string" ? { tone: "ok", text: built } : built;
      setVadNote({ tone: noteObj.tone || "ok", scope, text: noteObj.text });
    } catch (e) {
      setDraft((prev) => ({ ...prev, ...prevValues }));
      setVadNote({ tone: "bad", scope, text: `设置失败：${voiceErrorText(e)}` });
    } finally {
      setVadInFlightPrev(null);
      builtin.setBusy("");
    }
  };

  const toggleAddon = (item, checked) => {
    void saveVadPatch(
      { [item.kind]: checked },
      `local-addon-${item.kind}`,
      "addon",
      (next, savedForm, nextModels) => {
        if (!checked) return { tone: "ok", text: `已关闭“${item.title}” · ${restartEffect(next)}` };
        const selected = nextModels.find((m) => m.kind === item.kind && m.id === savedForm[`${item.kind}_model`]) || item.models[0];
        if (selected && !selected.installed) {
          return { tone: "warn", text: `已开启“${item.title}”开关，请点下方「下载」安装模型` };
        }
        if (localAddonPrereqNote(item.kind, savedForm, nextModels)) {
          return { tone: "warn", text: `已开启“${item.title}”开关（满足下方条件后自动生效）` };
        }
        return { tone: "ok", text: `已开启“${item.title}”${selected ? `（${selected.label}）` : ""} · ${restartEffect(next)}` };
      },
    );
  };

  const isModelChosen = (model) => {
    if (model.kind === "jev") return Boolean(form.jev_filter_enabled && canonicalLocalJevModel(form.jev_model) === model.id);
    if (model.kind === "vad" || model.kind === "asr" || model.kind === "tts" || model.kind === "kws") {
      return Boolean(form[model.kind] && form[`${model.kind}_model`] === model.id);
    }
    return false;
  };

  const primaryRows = useMemo(
    () => managedModels.filter((m) => {
      if (kindFilter !== "all" && bucketKind(m.kind) !== kindFilter) return false;
      const mv = localModelView(m);
      return Boolean(m.installed || mv.canCancel || m.progress?.state === "failed" || m.runtime_missing);
    }),
    [managedModels, kindFilter],
  );

  const downloadableRows = useMemo(
    () => managedModels.filter((m) => {
      if (kindFilter !== "all" && bucketKind(m.kind) !== kindFilter) return false;
      const mv = localModelView(m);
      return Boolean(!m.installed && !mv.canCancel && m.progress?.state !== "failed" && !m.runtime_missing);
    }),
    [managedModels, kindFilter],
  );

  const syncDraftAfterSchemeApply = (next, patch) => {
    const saved = localSettingsForm(next?.local?.settings);
    setDraft((prev) => {
      if (!prev) return saved;
      const merged = { ...prev };
      for (const key of [...Object.keys(patch || {}), "tts_speaker"]) merged[key] = saved[key];
      return merged;
    });
    setVoiceGroupOpen("builtin-model-asr", false);
    setVoiceGroupOpen("builtin-model-tts", false);
  };

  const recView = recommendedInstallView(models);
  const installRecommended = async () => {
    await Promise.all(recView.toStart.map((m) => modelAct(m.id, "下载模型", () => voiceApi.localDownload(m.id))));
  };

  const layout = localModelLayout(groups, baseline);
  const groupDirty = vadInFlightPrev ? formDirty(baseline, { ...form, ...vadInFlightPrev }, LOCAL_MODEL_KEYS) : dirty;
  const mirrorDirty = form.mirror !== baseline.mirror;

  return {
    group,
    local,
    models,
    baseline,
    form,
    update,
    error,
    result,
    groups,
    voices,
    fallbackTtsModel,
    colabActive,
    managedModels,
    installedModels,
    totalInstalledBytes,
    diskSegments,
    hwAccelText,
    layaSetup: layaSetupView(local.laya_setup, local.laya_env),
    jevRuntime: localJevRuntimeView(local.jev_runtime),
    layaSetupLocked: modelLocked("laya-setup"),
    kindFilter,
    setKindFilter,
    availRevealSeq,
    footerEditorOpen,
    setFooterEditorOpen,
    showFooterEditor: footerEditorOpen || mirrorDirty,
    mirrorDirty,
    vadNote,
    ttsVoicesModalModel,
    setTtsVoicesModalModel,
    layout,
    groupDirty,
    primaryRows,
    downloadableRows,
    recView,
    modelLocked,
    modelAct,
    isModelChosen,
    remove,
    saveVoice,
    pickSpeaker,
    pickFallbackTts,
    activateLocalModel,
    handleDownloadModel,
    toggleAddon,
    syncDraftAfterSchemeApply,
    installRecommended,
  };
}
