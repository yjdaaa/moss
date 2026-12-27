import React, { useEffect, useMemo, useState } from "react";
import { ChevronRight, Download, Trash2, Volume2, X } from "lucide-react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { SaveBar, VoiceGroup, focusVoiceGroup, setVoiceGroupOpen } from "../../../components/VoiceLayout.jsx";
import { LocalTtsVoicesModal } from "../LocalTtsVoicesModal.jsx";
import { canEnableAfterDownload, downloadAndEnable, liveModel } from "./enableAfterDownload.jsx";
import {
  LOCAL_MODEL_KEYS,
  COLAB_TTS_LOCKED_TEXT,
  builtinSourceSwitchPatch,
  canonicalLocalJevModel,
  formDirty,
  formatBytes,
  isAudioCppTtsModel,
  isRecommendedLocalModel,
  isSpeechTtsModel,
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
  LAYA_HINT_CLASS,
  LOCAL_MORE_REVEAL_EVENT,
  TONE_CLASS,
  consumeLocalMoreReveal,
  focusMixSelect,
  restartEffect,
} from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";
import { ColabBridgeSection } from "./ColabBridgeSection.jsx";
import { LocalTtsSettings } from "./LocalTtsSettings.jsx";
import { SchemeCardsSection } from "./SchemeCardsSection.jsx";

// Neon 统一克制冷色调（靛紫 / 蓝青 / 灰紫），严禁荧光粉与纯黄条
const DISK_KIND_META = [
  { key: "vad", label: "判停", color: "#64748b" },
  { key: "asr", label: "识别", color: "#5ca8c9" },
  { key: "jev", label: "Jev", color: "#7c6cff" },
  { key: "tts", label: "合成", color: "#9aa4f8" },
  { key: "vision", label: "视觉", color: "#5cb3a0" },
  { key: "addon", label: "附加插件", color: "#7e799c" },
];

const FILTER_CHIPS = [
  { key: "all", label: "全部" },
  { key: "vad", label: "判停" },
  { key: "asr", label: "识别" },
  { key: "jev", label: "Jev" },
  { key: "tts", label: "合成" },
  { key: "vision", label: "视觉" },
  { key: "addon", label: "附加插件" },
];

function bucketKind(kind) {
  if (kind === "kws" || kind === "speaker") return "addon";
  return kind;
}

function kindLabel(kind) {
  switch (kind) {
    case "vad":
      return "判停";
    case "asr":
      return "识别";
    case "jev":
      return "Jev";
    case "tts":
      return "合成";
    case "vision":
      return "视觉";
    case "kws":
      return "命令词抗噪";
    case "speaker":
      return "声纹";
    default:
      return kind || "其他";
  }
}

function formatDiskSummary(bytes) {
  const value = Number(bytes) || 0;
  if (value >= 1024 * 1024 * 1024) return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  return formatBytes(value);
}

/** 本地模型与磁盘（Neon 视觉重塑）：统一细容量条、高对比分类胶囊、平铺模型表、醒目可下载折叠条与单行可展开底栏。 */
export function LocalModelsGroup({ builtin }) {
  const { busy } = builtin;
  // 按模型各自加锁，点一个模型不再让其他模型的按钮变灰，可同时下载多个
  const [pending, setPending] = useState({});
  const [kindFilter, setKindFilter] = useState("all");
  const [availOpen, setAvailOpen] = useState(() => Boolean(consumeLocalMoreReveal()));
  const [footerEditorOpen, setFooterEditorOpen] = useState(false);
  const [vadNote, setVadNote] = useState(null);
  const [vadInFlightPrev, setVadInFlightPrev] = useState(null);

  useEffect(() => {
    const reveal = () => {
      consumeLocalMoreReveal();
      setKindFilter("all");
      setAvailOpen(true);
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

  // 2026-11-24 n111：补字库（kind === "font"）自动下载、不在界面列出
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
    ) {
      return;
    }
    await modelAct(model.id, "删除模型", () => voiceApi.localDelete(model.id));
  };

  const layaSetup = layaSetupView(local.laya_setup, local.laya_env);
  const jevRuntime = localJevRuntimeView(local.jev_runtime);
  const layaSetupLocked = modelLocked("laya-setup");
  const [ttsVoicesModalModel, setTtsVoicesModalModel] = useState(null);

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
  const applyVoiceFromModal = (targetModelId, speakerId, speakerItem) => saveVoice(targetModelId, speakerId, speakerItem);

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
          setPending((prev) => {
            const rest = { ...prev };
            delete rest[model.id];
            return rest;
          });
          const go = await showConfirm(
            `${err.message}\n\n是否仍要先只下载模型权重文件？装好 Python 后再点“准备运行环境”。`,
            {
              title: "无法自动准备 Laya 运行环境",
              tone: "warning",
              confirmText: "仍然下载",
              cancelText: "取消",
            },
          );
          if (!go) return;
          await modelAct(model.id, "下载模型", () => voiceApi.localDownload(`${model.id}:force`));
          return;
        }
        await showAlert(voiceErrorText(err), { title: "下载模型失败", tone: "error" });
      } finally {
        setPending((prev) => {
          const rest = { ...prev };
          delete rest[model.id];
          return rest;
        });
      }
      return;
    }
    await modelAct(model.id, "下载模型", () => voiceApi.localDownload(model.id));
  };

  const layout = localModelLayout(groups, baseline);
  const groupDirty = vadInFlightPrev ? formDirty(baseline, { ...form, ...vadInFlightPrev }, LOCAL_MODEL_KEYS) : dirty;
  const mirrorDirty = form.mirror !== baseline.mirror;
  const showFooterEditor = footerEditorOpen || mirrorDirty;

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
    if (model.kind === "jev") {
      return Boolean(form.jev_filter_enabled && canonicalLocalJevModel(form.jev_model) === model.id);
    }
    if (model.kind === "vad" || model.kind === "asr" || model.kind === "tts" || model.kind === "kws") {
      return Boolean(form[model.kind] && form[`${model.kind}_model`] === model.id);
    }
    return false;
  };

  const matchesFilter = (model) => kindFilter === "all" || bucketKind(model.kind) === kindFilter;

  // 已安装模型 + 正在下载/校验/安装或有报错的模型优先置顶展示
  const primaryRows = useMemo(
    () =>
      managedModels.filter((m) => {
        if (!matchesFilter(m)) return false;
        const mv = localModelView(m);
        return Boolean(m.installed || mv.canCancel || m.progress?.state === "failed" || m.runtime_missing);
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [managedModels, kindFilter],
  );

  const downloadableRows = useMemo(
    () =>
      managedModels.filter((m) => {
        if (!matchesFilter(m)) return false;
        const mv = localModelView(m);
        return Boolean(!m.installed && !mv.canCancel && m.progress?.state !== "failed" && !m.runtime_missing);
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [managedModels, kindFilter],
  );

  const repairRuntime = (model, view) =>
    model.runtime_missing && !view.canCancel && (
      <button
        type="button"
        className="btn btn-ghost btn-sm"
        disabled={modelLocked(model.id)}
        onClick={() => modelAct(model.id, "准备推理组件", () => voiceApi.localDownload(`${model.id}:runtime`))}
      >
        准备推理组件
      </button>
    );

  const renderFlatTable = (rows, tableId) => (
    <div className="ob-tbl voice-tbl voice-tbl--flat" id={tableId}>
      <table>
        <thead>
          <tr>
            <th>模型</th>
            <th>用途</th>
            <th>大小</th>
            <th>状态</th>
            <th>操作</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((model) => {
            const view = localModelView(model);
            const chosen = isModelChosen(model);
            const isTts = model.kind === "tts";
            const isJev = model.kind === "jev";
            const isFallback = isTts && !form.tts && fallbackTtsModel?.id === model.id;
            const canSetFallback =
              isTts &&
              !form.tts &&
              Boolean(model.installed) &&
              (!isAudioCppTtsModel(model) || Boolean(local.tts_clone_ref?.configured)) &&
              fallbackTtsModel?.id !== model.id;
            const canSwitchVad = model.kind === "vad" && Boolean(model.installed) && !chosen;
            const canActivate =
              Boolean(model.installed && !model.runtime_missing && !chosen) &&
              (model.kind === "asr" || model.kind === "tts" || model.kind === "jev");

            return (
              <tr key={model.id} id={`voice-local-row-${model.id}`} className={chosen ? "on" : ""}>
                <td className="voice-model-cell">
                  <div className="voice-model-name">
                    {isTts && !isAudioCppTtsModel(model) ? (
                      <button
                        type="button"
                        className="voice-tts-model-trigger"
                        onClick={() => setTtsVoicesModalModel(model)}
                        title="点击查看支持的语言包、全部音色并试听本机缓存语音"
                        id={`voice-local-tts-open-${model.id}`}
                      >
                        <b>{model.label}</b>
                        <span className="voice-tts-trigger-chip">
                          <Volume2 size={12} aria-hidden="true" /> 语言包与试听
                        </span>
                      </button>
                    ) : (
                      <b>{model.label}</b>
                    )}
                    {isRecommendedLocalModel(model.kind, model.id) && (
                      <span className="voice-rec-tag" id={`voice-local-recommended-${model.id}`}>
                        推荐
                      </span>
                    )}
                    {chosen && <span className="voice-inuse-pill">当前选用</span>}
                    {isFallback && <span className="ob-pill ob-pill--info voice-tag">当前兜底</span>}
                    {model.streaming && <span className="ob-pill ob-pill--info voice-tag">边说边识别</span>}
                    {isJev && (
                      <span className="ob-pill ob-pill--info voice-tag">
                        {model.id === "laya_multilingual" ? "需 Python 环境" : "免 Python"}
                      </span>
                    )}
                  </div>
                  {model.note && <div className="ob-sub">{model.note}</div>}
                </td>
                <td className="voice-kind-cell">{kindLabel(model.kind)}</td>
                <td className="mono voice-size">{formatBytes(model.size)}</td>
                <td className="voice-status">
                  {chosen && model.installed && !model.runtime_missing ? (
                    <span className="voice-inuse-pill">{kindLabel(model.kind)}在用</span>
                  ) : (
                    <span className={`ob-pill ${TONE_CLASS[view.tone]}`}>{view.text}</span>
                  )}
                  {view.detail && <div className="ob-sub voice-bad">{view.detail}</div>}
                  {view.percent !== null && (
                    <div className="voice-progress voice-progress--neon" aria-hidden="true">
                      <span style={{ width: `${view.percent}%` }} />
                    </div>
                  )}
                </td>
                <td>
                  <span className="voice-actions">
                    {canSwitchVad && (
                      <button
                        type="button"
                        className="voice-link-btn"
                        onClick={() => focusMixSelect("vad")}
                        title="拾音判停用哪个，在本页顶部「对话流程（5 步）」第 1 步的下拉框里选"
                        id={`voice-local-use-vad-${model.id}`}
                      >
                        去顶部选用
                      </button>
                    )}
                    {canActivate && (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => void activateLocalModel(model)}
                        id={`voice-local-activate-${model.id}`}
                      >
                        使用这个模型
                      </button>
                    )}
                    {canSetFallback && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => pickFallbackTts(model)}
                        id={`voice-local-fallback-${model.id}`}
                        title="只在顶部语音合成用云端、云端出错时才用这个本地模型顶替"
                      >
                        设为云端备用
                      </button>
                    )}
                    {repairRuntime(model, view)}
                    {view.canDownload && (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => void handleDownloadModel(model)}
                        id={`voice-local-download-${model.id}`}
                      >
                        <Download size={12} aria-hidden="true" /> 下载
                      </button>
                    )}
                    {view.canCancel && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => modelAct(model.id, "取消下载", () => voiceApi.localCancel(model.id))}
                        id={`voice-local-cancel-${model.id}`}
                      >
                        <X size={12} aria-hidden="true" /> 取消
                      </button>
                    )}
                    {view.canDelete && (
                      <button
                        type="button"
                        className="btn btn-danger-ghost btn-sm"
                        disabled={modelLocked(model.id)}
                        onClick={() => remove(model)}
                        id={`voice-local-delete-${model.id}`}
                      >
                        <Trash2 size={12} aria-hidden="true" /> 删除
                      </button>
                    )}
                  </span>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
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

  const VAD_NOTE_CLASS = { ok: "voice-hint--ok", warn: "voice-hint--warn", bad: "voice-hint--bad" };
  const hasJevModels = managedModels.some((m) => m.kind === "jev");
  const hasTtsModels = managedModels.some((m) => m.kind === "tts");
  const on = [
    ...groups.filter((item) => baseline[item.kind]).map((item) => item.title),
    ...(colabActive ? ["Colab T4 联动"] : []),
  ];
  const groupSummary = installedModels.length
    ? `已装 ${installedModels.length} 个 · 占 ${formatDiskSummary(totalInstalledBytes)}${on.length ? ` · 已开启 ${on.join("、")}` : ""}`
    : on.length
      ? `已开启：${on.join("、")}`
      : "未开启";

  const showSpeechHint =
    hasTtsModels &&
    managedModels.some((m) => m.kind === "tts" && isSpeechTtsModel(m) && (m.id === form.tts_model || m.installed)) &&
    Boolean(local.speech_env?.summary);
  const showAudioCppHint =
    hasTtsModels &&
    managedModels.some((m) => m.kind === "tts" && isAudioCppTtsModel(m) && (m.id === form.tts_model || m.installed)) &&
    Boolean(local.audiocpp_env?.summary);

  return (
    <VoiceGroup id="local-models" title="本地模型与磁盘" summary={groupSummary} dirty={groupDirty}>
      <div className="voice-stack" id="voice-local-default">
        {!local.helper_found && (
          <div className="voice-hint voice-hint--warn">
            没有找到本地模型程序 moss-voice-local（应与 MOSS 放在同一目录）。可以先下载模型，但打开本地开关后内置服务将无法启动。
          </div>
        )}

        {/* 1. Neon 5px 统一冷紫/靛蓝细容量条 + 单行图例与硬件加速 */}
        <div className="voice-disk-wrap" id="voice-local-disk-bar">
          <div className="voice-disk-bar" role="img" aria-label="已安装本地模型磁盘占用">
            {diskSegments.length > 0 ? (
              diskSegments.map((seg) => (
                <span
                  key={seg.key}
                  style={{
                    width: `${Math.max(1.5, (seg.bytes / totalInstalledBytes) * 100)}%`,
                    backgroundColor: seg.color,
                  }}
                  title={`${seg.label} ${formatDiskSummary(seg.bytes)}`}
                />
              ))
            ) : (
              <span className="voice-disk-empty" style={{ width: "100%" }} />
            )}
          </div>
          <div className="voice-disk-meta">
            <div className="voice-disk-legend">
              {diskSegments.length > 0 ? (
                diskSegments.map((seg) => (
                  <span key={seg.key}>
                    <i style={{ backgroundColor: seg.color }} aria-hidden="true" />
                    {seg.label} {formatDiskSummary(seg.bytes)}
                  </span>
                ))
              ) : (
                <span>本机尚未安装本地模型</span>
              )}
            </div>
            <span className="voice-hw-note" id="voice-local-hw-note">
              {hwAccelText}
            </span>
          </div>
        </div>

        {/* 2. 推荐方案紧凑状态条 + 紧凑版「一键套用方案」 */}
        <div className="voice-local-recommended" id="voice-local-recommended">
          <span className={recView.installed ? "voice-ok" : ""} id="voice-local-recommended-status" role="status">
            {recView.installed ? "✓ " : ""}
            {recView.text}
          </span>
          {recView.ready && !recView.installed && (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={Boolean(busy) || recView.downloading || recView.toStart.length === 0}
              onClick={() => void installRecommended()}
              id="voice-local-install-recommended"
            >
              <Download size={12} aria-hidden="true" /> {recView.buttonLabel}
            </button>
          )}
          <span className="voice-muted">
            {recView.installed ? "在上方「换成推荐模型」或下方方案条一键启用。" : "也可直接在下方套用任意一套方案。"}
          </span>
          {recView.failedText && (
            <span className="voice-bad" role="alert" id="voice-local-recommended-error">
              {recView.failedText}
            </span>
          )}
        </div>

        <SchemeCardsSection
          builtin={builtin}
          onApplied={syncDraftAfterSchemeApply}
          downloadModel={(id) => modelAct(id, "下载模型", () => voiceApi.localDownload(id))}
        />
      </div>

      {/* 3. 高对比分段分类胶囊 + 平铺无套娃模型表 + 醒目「还可以下载的模型（N 个）」折叠条 */}
      <div className="voice-stack" id="voice-local-models">
        <div className="voice-chip-row" role="group" aria-label="按用途筛选本地模型" id="voice-local-filter-chips">
          {FILTER_CHIPS.map((chip) => {
            const count =
              chip.key === "all"
                ? managedModels.length
                : managedModels.filter((m) => bucketKind(m.kind) === chip.key).length;
            if (chip.key !== "all" && count === 0) return null;
            const active = kindFilter === chip.key;
            return (
              <button
                key={chip.key}
                type="button"
                className={`voice-chip${active ? " is-active" : ""}`}
                aria-pressed={active}
                id={`voice-local-chip-${chip.key}`}
                onClick={() => setKindFilter(chip.key)}
              >
                {chip.label}
                <span className="voice-chip-count">{count}</span>
              </button>
            );
          })}
        </div>

        {primaryRows.length > 0 ? (
          renderFlatTable(primaryRows, "voice-local-installed-table")
        ) : (
          <p className="voice-muted">当前分类下还没有已安装的模型，可展开下方列表下载。</p>
        )}

        {downloadableRows.length > 0 && (
          <details
            className="voice-avail-details"
            id="voice-local-avail-fold"
            open={availOpen}
            onToggle={(e) => setAvailOpen(Boolean(e.currentTarget.open))}
          >
            <summary className="voice-avail-fold">
              <Download size={14} className="voice-avail-fold-ico" aria-hidden="true" />
              <span>还可以下载的模型</span>
              <span className="voice-avail-fold-count">{downloadableRows.length} 个</span>
              <span className="voice-avail-fold-hint">{availOpen ? "收起列表" : "展开查看"}</span>
              <ChevronRight size={14} className="voice-avail-fold-chev" aria-hidden="true" />
            </summary>
            <div className="voice-avail-box">
              {renderFlatTable(downloadableRows, "voice-local-available-table")}
            </div>
          </details>
        )}

        {/* 4. 判停附加插件（命令词抗噪，平铺单层条，无 4 层套框） */}
        {layout.addons.length > 0 && (
          <div className="voice-flat-section" id="voice-local-vad-addons">
            <div className="voice-field-head">
              <b>
                判停附加插件
                <span className="ob-pill ob-pill--ok voice-tag voice-role-tag" data-role="addon">
                  可叠加
                </span>
              </b>
              <span className="voice-muted">挂在本地主判停上协同工作，勾选后自动保存</span>
            </div>
            {vadNote?.scope === "addon" && (
              <div
                className={`voice-hint ${VAD_NOTE_CLASS[vadNote.tone] || "voice-hint--ok"}`}
                id="voice-local-vad-action-note"
                role={vadNote.tone === "bad" ? "alert" : "status"}
              >
                {vadNote.text}
              </div>
            )}
            {layout.addons.map((item) => {
              const prereq = localAddonPrereqNote(item.kind, form, models);
              return (
                <div className="voice-stack" key={item.kind} id={`voice-local-group-${item.kind}`}>
                  <label className="voice-check">
                    <input
                      type="checkbox"
                      id={`voice-local-${item.kind}-toggle`}
                      checked={Boolean(form[item.kind])}
                      disabled={Boolean(busy)}
                      onChange={(e) => toggleAddon(item, e.target.checked)}
                    />
                    <span>启用命令词抗噪</span>
                  </label>
                  <p className="voice-muted voice-role-note" id={`voice-local-${item.kind}-note`}>
                    跑在本地主判停上，机器轰鸣时也能听清“停 / 退下”这类短命令；要先启用本地主判停。
                  </p>
                  {prereq && (
                    <div className="voice-hint voice-hint--warn" id={`voice-local-${item.kind}-prereq`}>
                      {prereq}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {/* 5. Jev 本机加速与 Laya 环境准备（有 Jev 模型且存在状态信息时平铺呈现） */}
        {hasJevModels && (local.onejev_env?.summary || jevRuntime || layaSetup) && (
          <div className="voice-flat-section" id="voice-local-group-jev">
            <div className="voice-field-head">
              <b>Jev 本机运行环境</b>
              <button
                type="button"
                className="voice-link-btn"
                onClick={() => focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev")}
                id="voice-local-jev-goto"
              >
                去 Jev 设置
              </button>
            </div>
            {local.onejev_env?.summary && (
              <div className="voice-hint" id="voice-local-onejev-env-hint">
                OneJev 1.6 本机硬件加速：{local.onejev_env.summary}
              </div>
            )}
            {jevRuntime && (
              <div className={`voice-hint ${LAYA_HINT_CLASS[jevRuntime.tone] || ""}`} id="voice-local-jev-runtime" role="status">
                <div>{jevRuntime.text}</div>
                {jevRuntime.detail && <div className="ob-sub">{jevRuntime.detail}</div>}
              </div>
            )}
            {layaSetup && (
              <div className={`voice-hint ${LAYA_HINT_CLASS[layaSetup.tone] || ""}`} id="voice-local-laya-setup">
                <div>{layaSetup.text}</div>
                {layaSetup.detail && <div className="ob-sub mono voice-laya-setup-detail">{layaSetup.detail}</div>}
                {(layaSetup.canStart || layaSetup.canCancel) && (
                  <span className="voice-actions">
                    {layaSetup.canStart && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        disabled={layaSetupLocked}
                        onClick={() => modelAct("laya-setup", "准备 Laya 运行环境", () => voiceApi.localLayaSetup("start"))}
                        id="voice-local-laya-setup-start"
                      >
                        {layaSetup.startLabel}
                      </button>
                    )}
                    {layaSetup.canCancel && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        disabled={layaSetupLocked}
                        onClick={() => modelAct("laya-setup", "取消准备", () => voiceApi.localLayaSetup("cancel"))}
                        id="voice-local-laya-setup-cancel"
                      >
                        <X size={12} aria-hidden="true" /> 取消准备
                      </button>
                    )}
                  </span>
                )}
              </div>
            )}
          </div>
        )}

        {/* 6. 本地语音合成音色与语速（平铺，直接试听） */}
        {hasTtsModels && (
          <div className="voice-flat-section" id="voice-local-group-tts">
            <div className="voice-field-head">
              <b>本地合成音色与语速</b>
              <span className="voice-muted">音色选好即保存，语速改完点底部保存</span>
            </div>
            {showSpeechHint && (
              <div className="voice-hint" id="voice-local-speech-env-hint">
                Qwen3-TTS 本机运行时（speech.cpp）：{local.speech_env.summary}
              </div>
            )}
            {showAudioCppHint && (
              <div className="voice-hint" id="voice-local-audiocpp-env-hint">
                Qwen3-TTS 离线克隆引擎（audio.cpp）：{local.audiocpp_env.summary}
              </div>
            )}
            <LocalTtsSettings
              form={form}
              update={update}
              models={models}
              voices={voices}
              local={local}
              onPickSpeaker={pickSpeaker}
              speakerSaving={Boolean(busy)}
              onBrowse={() => {
                const target =
                  models.find((m) => m.kind === "tts" && m.id === form.tts_model) ||
                  models.find((m) => m.kind === "tts");
                if (target) setTtsVoicesModalModel(target);
              }}
            />
          </div>
        )}

        {/* 7. Colab T4 临时接管联动 */}
        <ColabBridgeSection builtin={builtin} />

        {/* 8. 单行可展开底栏：下载源 · 存放目录 [更改] */}
        <div className="voice-lm-footer" id="voice-local-footer">
          <div className="voice-lm-footer-row">
            <span>
              下载源：<b>{form.mirror.trim() ? "自定义镜像" : "官方源"}</b>
            </span>
            <span className="voice-lm-footer-sep" aria-hidden="true">
              ·
            </span>
            <span>
              存放目录：
              <span className="mono voice-lm-footer-path">{local.models_dir || "默认模型目录"}</span>
            </span>
            <button
              type="button"
              className="btn btn-ghost btn-sm voice-push"
              id="voice-local-footer-toggle"
              aria-expanded={showFooterEditor}
              onClick={() => setFooterEditorOpen((prev) => !prev)}
            >
              {showFooterEditor ? "收起" : "更改"}
            </button>
          </div>
          {showFooterEditor && (
            <div className="voice-lm-footer-editor" id="voice-local-footer-editor">
              <div className="voice-form-grid">
                <label className="voice-wide">
                  <span>模型下载地址（留空用官方地址，支持镜像，下载均校验 SHA-256）</span>
                  <input
                    className="text-input mono"
                    value={form.mirror}
                    placeholder={local.default_mirror || ""}
                    onChange={(e) => update("mirror", e.target.value)}
                    spellCheck="false"
                    autoComplete="off"
                    id="voice-local-mirror-input"
                  />
                  {local.models_dir && <small className="voice-muted mono">本地模型存放目录：{local.models_dir}</small>}
                </label>
              </div>
            </div>
          )}
        </div>

        {groupDirty && error && <div className="voice-hint voice-hint--bad">{error}</div>}
        <p className="voice-muted" id="voice-local-save-hint">
          判停附加插件、音色、备用模型点选即生效；语速和下载地址要点「保存本地模型设置」。
        </p>
        <SaveBar
          id="voice-local-save"
          target="本地模型设置"
          dirty={groupDirty}
          busy={Boolean(busy)}
          saving={busy === "local-save-本地模型设置"}
          blocked={error ? "请先改正上面的错误" : ""}
          result={result}
          onSave={() => group.save("本地模型设置")}
        />
      </div>

      <LocalTtsVoicesModal
        visible={Boolean(ttsVoicesModalModel)}
        modelId={ttsVoicesModalModel?.id || ""}
        model={liveModel(builtin.status, ttsVoicesModalModel?.id)}
        status={builtin.status}
        setStatus={builtin.setStatus}
        modelLabel={ttsVoicesModalModel?.label || ""}
        currentTtsOn={Boolean(baseline.tts)}
        currentModelId={baseline.tts_model || ""}
        currentSpeaker={baseline.tts_speaker ?? null}
        onApplyVoice={applyVoiceFromModal}
        onDownloadModel={(targetId) => modelAct(targetId, "下载模型", () => voiceApi.localDownload(targetId))}
        onDownloadAndEnable={canEnableAfterDownload(ttsVoicesModalModel) && !colabActive
          ? (sp) => downloadAndEnable({
            model: liveModel(builtin.status, ttsVoicesModalModel.id),
            speaker: sp.id,
            speakerName: `#${sp.id} ${sp.name}`,
            setStatus: builtin.setStatus,
          })
          : null}
        onClose={() => setTtsVoicesModalModel(null)}
      />
    </VoiceGroup>
  );
}
