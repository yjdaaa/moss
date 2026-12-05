import React, { useEffect, useState } from "react";
import { X, Trash2, Download, Volume2 } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import { SaveBar, VoiceGroup, focusVoiceGroup, setVoiceGroupOpen } from "../VoiceLayout.jsx";
import { LocalTtsVoicesModal } from "../LocalTtsVoicesModal.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import {
  LOCAL_MODEL_KEYS,
  canonicalLocalJevModel,
  formDirty,
  formatBytes,
  isAudioCppTtsModel,
  isLocalJevModel,
  isRecommendedLocalModel,
  isSpeechTtsModel,
  localAddonPrereqNote,
  localModelGroups,
  localModelLayout,
  localModelSettingsError,
  localModelView,
  layaSetupView,
  managedCloneActive,
  RECOMMENDED_LOCAL_MODELS,
  recommendedInstallView,
  localJevRuntimeView,
  localModelDeleteText,
  localGroupPatch,
  localSettingsForm,
  resolveFallbackTtsModel,
  selectLocalModel,
  selectedVoices,
  voiceErrorText,
} from "../../voiceState.js";
import { restartEffect, TONE_CLASS, LAYA_HINT_CLASS, focusMixSelect, LOCAL_MORE_REVEAL_EVENT, consumeLocalMoreReveal } from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";
import { ColabBridgeSection } from "./ColabBridgeSection.jsx";
import { LocalTtsSettings } from "./LocalTtsSettings.jsx";
import { SchemeCardsSection } from "./SchemeCardsSection.jsx";

/** 本地模型（NV6）：判停、识别、合成各有几个可选模型，每类选一个、可分别下载。 */
export function LocalModelsGroup({ builtin }) {
  const { busy } = builtin;
  // 2026-11-07：下载 / 取消 / 删除按模型各自加锁，点一个模型不再让其他模型的按钮变灰，可同时下载多个
  const [pending, setPending] = useState({});
  // 顶部下拉选了收起区里还没下载的备选判停时，自动展开备选主判停折叠框（#voice-local-vad-alt）。
  const [vadAltOverride, setVadAltOverride] = useState(() => (consumeLocalMoreReveal() ? true : null));
  const [vadNote, setVadNote] = useState(null);
  const [vadInFlightPrev, setVadInFlightPrev] = useState(null);
  useEffect(() => {
    const reveal = () => {
      consumeLocalMoreReveal();
      setVadAltOverride(true);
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
  const on = [
    ...groups.filter((item) => baseline[item.kind]).map((item) => item.title),
    ...(colabActive ? ["Colab T4 联动"] : []),
  ];
  const remove = async (model) => {
    if (!(await showConfirm(localModelDeleteText(model, models, local, baseline), { title: "删除模型？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "删除模型" }))) return;
    await modelAct(model.id, "删除模型", () => voiceApi.localDelete(model.id));
  };
  const layaSetup = layaSetupView(local.laya_setup, local.laya_env);
  const jevRuntime = localJevRuntimeView(local.jev_runtime);
  const layaSetupLocked = modelLocked("laya-setup");
  const [ttsVoicesModalModel, setTtsVoicesModalModel] = useState(null);
  // n213：弹窗里的「选用」与音色下拉都是即时保存，只写所选模型与音色，不改顶部“语音合成”用谁；
  // 要让对话用本机合成，仍在顶部链路栏选用。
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

  const layout = localModelLayout(groups, baseline);
  const vadAltOpen = vadAltOverride ?? layout.vadAltOpen;
  // 就地保存判停/插件在途期间屏蔽乐观草稿触发的整组“未保存”闪烁，但保留 tts_speed / mirror 等真实未保存草稿提示
  const groupDirty = vadInFlightPrev ? formDirty(baseline, { ...form, ...vadInFlightPrev }, LOCAL_MODEL_KEYS) : dirty;
  const isAddon = (kind) => kind === "kws";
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
  const groupStatus = (item) => {
    const activeOn = Boolean(form[item.kind]);
    const selected = models.find((model) => model.kind === item.kind && model.id === form[`${item.kind}_model`]);
    if (item.kind === "vision") return "下载后在上方「视觉理解」卡片选用";
    if (isAddon(item.kind)) {
      if (activeOn) return selected?.installed ? `已开启：${selected.label}` : `已开启 ${selected?.label || item.title}（未下载，暂不生效）`;
      return "未开启（需主判停用本地模型）";
    }
    if (activeOn) return selected?.installed ? `当前选用：${selected.label}` : `已选 ${selected?.label || "本地模型"}（未下载）`;
    if (item.kind === "vad") return "当前使用：内置能量判停（免下载）";
    const managedClone = item.kind === "tts" ? managedCloneActive({ local }) : null;
    if (managedClone) return `顶部使用：本机声音克隆（${managedClone.name}）`;
    if (item.kind === "tts" && fallbackTtsModel) return `顶部使用：云端（异常兜底：${fallbackTtsModel.label}）`;
    return "顶部使用：云端模型";
  };
  // n111 / n181：主判停引擎标“多选一”，判停附加插件单独分区并标“可叠加”
  const ROLE_TAG = { replace: "多选一", addon: "可叠加" };
  const VAD_NOTE_CLASS = { ok: "voice-hint--ok", warn: "voice-hint--warn", bad: "voice-hint--bad" };
  const ROLE_NOTE = {
    kws: "跑在本地主判停上，机器轰鸣时也能听清“停 / 退下”这类短命令；要先启用本地主判停。",
  };
  const activeAddonTitles = layout.addons
    .filter((item) => Boolean(form[item.kind]))
    .map((item) => item.title);
  const renderHead = (item, title, showStatus = true, role = null, extraAction = null) => (
    <div className="voice-field-head">
      <b>
        {title}
        {role && (
          <span className={`ob-pill ${role === "replace" ? "ob-pill--info" : "ob-pill--off"} voice-tag voice-role-tag`} data-role={role}>
            {ROLE_TAG[role]}
          </span>
        )}
      </b>
      {showStatus && (item.models.length > 0 || item.kind === "vad") && (
        <span className="voice-muted voice-head-status">
          {groupStatus(item)}
          {extraAction}
        </span>
      )}
    </div>
  );
  const renderNote = (kind) => ROLE_NOTE[kind] && <p className="voice-muted voice-role-note" id={`voice-local-${kind}-note`}>{ROLE_NOTE[kind]}</p>;
  const renderToggle = (item) => {
    const prereq = localAddonPrereqNote(item.kind, form, models);
    return (
      <>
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
        {/* n130 / n181：缺前提或未下载模型时勾上也不生效，提前说清楚 */}
        {prereq && (
          <div className="voice-hint voice-hint--warn" id={`voice-local-${item.kind}-prereq`}>
            {prereq}
          </div>
        )}
      </>
    );
  };
  const repairRuntime = (model, view) => model.runtime_missing && !view.canCancel && (
    <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)}
      onClick={() => modelAct(model.id, "准备推理组件", () => voiceApi.localDownload(`${model.id}:runtime`))}>
      准备推理组件
    </button>
  );
  const renderTable = (item) => {
    const selectedId = form[`${item.kind}_model`];
    const activeOn = Boolean(form[item.kind]);
    return (
      <div className="ob-tbl voice-tbl">
        <table>
          <thead>
            <tr>
              <th>{item.title}模型</th>
              <th>大小</th>
              <th>状态</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {item.models.map((model) => {
              const view = localModelView(model);
              const chosen = activeOn && model.id === selectedId;
              const canSwitchVad = item.kind === "vad" && Boolean(model.installed) && !chosen;
              const isFallback = item.kind === "tts" && !activeOn && fallbackTtsModel?.id === model.id;
              const canSetFallback =
                item.kind === "tts" &&
                !activeOn &&
                Boolean(model.installed) &&
                (!isAudioCppTtsModel(model) || Boolean(local.tts_clone_ref?.configured)) &&
                fallbackTtsModel?.id !== model.id;
              return (
                <tr key={model.id} id={`voice-local-row-${model.id}`} className={chosen ? "on" : ""}>
                  <td className="voice-model-cell">
                    <div className="voice-model-name">
                      {item.kind === "tts" && !isAudioCppTtsModel(model) ? (
                        <button
                          type="button"
                          className="voice-tts-model-trigger"
                          onClick={() => setTtsVoicesModalModel(model)}
                          title="点击查看支持的语言包、全部音色并试听本机缓存语音"
                          id={`voice-local-tts-open-${model.id}`}
                        >
                          <b>{model.label}</b>
                          <span className="voice-tts-trigger-chip">
                            <Volume2 size={12} /> 语言包与试听
                          </span>
                        </button>
                      ) : (
                        <b>{model.label}</b>
                      )}
                      {isRecommendedLocalModel(item.kind, model.id) && (
                        <span className="ob-pill ob-pill--ok voice-tag" id={`voice-local-recommended-${model.id}`}>
                          推荐
                        </span>
                      )}
                      {chosen && <span className="ob-pill ob-pill--ok voice-tag">当前选用</span>}
                      {isFallback && <span className="ob-pill ob-pill--info voice-tag">当前兜底</span>}
                      {model.streaming && <span className="ob-pill ob-pill--info voice-tag">边说边识别</span>}
                    </div>
                    <div className="ob-sub">{model.note}</div>
                  </td>
                  <td className="mono voice-size">{formatBytes(model.size)}</td>
                  <td className="voice-status">
                    <span className={`ob-pill ${TONE_CLASS[view.tone]}`}>{view.text}</span>
                    {view.detail && <div className="ob-sub voice-bad">{view.detail}</div>}
                    {view.percent !== null && (
                      <div className="voice-progress" aria-hidden="true">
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
                          title="拾音判停用哪个，只在本页顶部「当前语音链路」第 1 栏下拉里选"
                          id={`voice-local-use-vad-${model.id}`}
                        >
                          去顶部选用
                        </button>
                      )}
                      {canSetFallback && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => pickFallbackTts(model)} id={`voice-local-fallback-${model.id}`} title="只在顶部语音合成用云端、云端出错时才用这个本地模型顶替；要直接改用本地合成，请在顶部链路栏第 5 栏选用">
                          设为云端出错时备用
                        </button>
                      )}
                      {repairRuntime(model, view)}
                      {view.canDownload && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => modelAct(model.id, "下载模型", () => voiceApi.localDownload(model.id))} id={`voice-local-download-${model.id}`}>
                          <Download size={13} /> 下载
                        </button>
                      )}
                      {view.canCancel && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => modelAct(model.id, "取消下载", () => voiceApi.localCancel(model.id))} id={`voice-local-cancel-${model.id}`}>
                          <X size={13} /> 取消
                        </button>
                      )}
                      {view.canDelete && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => remove(model)} id={`voice-local-delete-${model.id}`}>
                          <Trash2 size={13} /> 删除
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
  };

  // 2026-11-25：本地模型按顶部“当前语音链路”的执行顺序排列（1 判停 → 2 识别 → 3 Jev → 4 大模型 → 5 合成），
  // 不在链路里的视觉理解、声纹放最后；序号与顶部各栏一致，方便对照
  const renderOther = (kind, order = "") => {
    const item = layout.others.find((group) => group.kind === kind);
    if (!item) return null;
    return (
      <div className="voice-local-group" id={`voice-local-group-${item.kind}`}>
        {renderHead(item, `${order}${item.title}模型包`)}
        {item.kind === "tts" &&
          (item.models.some((m) => isSpeechTtsModel(m) && (m.id === form.tts_model || m.installed))) &&
          local.speech_env?.summary && (
            <div className="voice-hint" id="voice-local-speech-env-hint">
              Qwen3-TTS 本机运行时（speech.cpp）：{local.speech_env.summary}
            </div>
          )}
        {item.kind === "tts" &&
          (item.models.some((m) => isAudioCppTtsModel(m) && (m.id === form.tts_model || m.installed))) &&
          local.audiocpp_env?.summary && (
            <div className="voice-hint" id="voice-local-audiocpp-env-hint">
              Qwen3-TTS 离线克隆引擎（audio.cpp）：{local.audiocpp_env.summary}
            </div>
          )}
        {renderTable(item)}
        {/* 2026-11-25：音色与语速从卡片底部挪到合成模型包里，选完模型就近调整，仍随“保存本地模型设置”提交 */}
        {item.kind === "tts" && (
          <LocalTtsSettings
            form={form}
            update={update}
            models={models}
            voices={voices}
            local={local}
            onPickSpeaker={pickSpeaker}
            speakerSaving={Boolean(busy)}
            onBrowse={() => {
              const target = models.find((m) => m.kind === "tts" && m.id === form.tts_model) || models.find((m) => m.kind === "tts");
              if (target) setTtsVoicesModalModel(target);
            }}
          />
        )}
      </div>
    );
  };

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
  const summaryAsr = layout.others.find((item) => item.kind === "asr");
  const summaryTts = layout.others.find((item) => item.kind === "tts");
  const summaryVision = layout.others.find((item) => item.kind === "vision");
  const jevPack = models.filter((model) => model.kind === "jev");
  const jevSummary =
    form.jev_filter_enabled && isLocalJevModel(form.jev_model)
      ? `当前选用：${jevPack.find((m) => m.id === canonicalLocalJevModel(form.jev_model))?.label || form.jev_model}`
      : form.jev_filter_enabled
        ? `顶部使用：云端 Jev（${form.jev_model}）`
        : "顶部未启用";
  const summaryRows = [
    { key: "vad", label: "拾音判停", text: groupStatus(layout.vadMain) },
    summaryAsr && { key: "asr", label: "语音识别", text: groupStatus(summaryAsr) },
    jevPack.length > 0 && { key: "jev", label: "Jev 粗筛", text: jevSummary },
    summaryTts && { key: "tts", label: "语音合成", text: groupStatus(summaryTts) },
    summaryVision && { key: "vision", label: "视觉理解", text: groupStatus(summaryVision) },
  ].filter(Boolean);
  // 明细表默认收在“高级”里；有下载失败、Jev 运行出错、未保存草稿，或用了推荐之外的模型 / 下载镜像时自动展开
  const nonDefaultChoice =
    (baseline.vad && baseline.vad_model !== RECOMMENDED_LOCAL_MODELS.vad) ||
    (baseline.asr && baseline.asr_model !== RECOMMENDED_LOCAL_MODELS.asr) ||
    (baseline.tts && baseline.tts_model !== RECOMMENDED_LOCAL_MODELS.tts) ||
    Boolean(baseline.mirror) ||
    colabActive;
  const advancedAutoOpen =
    Boolean(nonDefaultChoice) ||
    groupDirty ||
    Boolean(vadNote && vadNote.tone === "bad") ||
    jevRuntime?.tone === "bad" ||
    models.some((model) => model.progress?.state === "failed");

  return (
    <VoiceGroup id="local-models" title="本地模型与音色" summary={on.length ? `已开启：${on.join("、")}` : "未开启"} dirty={groupDirty}>
      <div className="voice-stack" id="voice-local-default">
        {!local.helper_found && (
          <div className="voice-hint voice-hint--warn">没有找到本地模型程序 moss-voice-local（应与 MOSS 放在同一目录）。可以先下载模型，但打开本地开关后内置服务将无法启动。</div>
        )}
        <p className="voice-muted">
          断网可用的本地模型在这里下载和管理，按上方「当前语音链路」的顺序排列；启用哪个模型在上方下拉框切换，选了还没下载的模型会直接跳到这里它那一行。
        </p>
        <div className="voice-local-recommended" id="voice-local-recommended">
          <span className={recView.installed ? "voice-ok" : ""} id="voice-local-recommended-status" role="status">
            {recView.installed ? "✓ " : ""}
            {recView.text}
          </span>
          {recView.ready && !recView.installed && (
            <button
              type="button"
              className="btn btn-primary"
              disabled={Boolean(busy) || recView.downloading || recView.toStart.length === 0}
              onClick={() => void installRecommended()}
              id="voice-local-install-recommended"
            >
              <Download size={13} /> {recView.buttonLabel}
            </button>
          )}
          <span className="voice-muted">
            {recView.installed ? "要用它，在上方点「使用推荐配置」。" : "只下载，装好后在上方点「使用推荐配置」启用。"}
          </span>
          {recView.failedText && (
            <span className="voice-bad" role="alert" id="voice-local-recommended-error">
              {recView.failedText}
            </span>
          )}
        </div>
        <ul className="voice-local-summary" id="voice-local-summary">
          {summaryRows.map((row) => (
            <li key={row.key} id={`voice-local-summary-${row.key}`}>
              <b>{row.label}</b>
              <span className="voice-muted">{row.text}</span>
            </li>
          ))}
        </ul>
      </div>
      <AdvancedFold
        id="voice-local-advanced"
        label="高级：模型明细、一键方案、下载地址"
        hint="逐个下载 / 删除模型、备选判停、附加插件、Jev 包、Colab、声纹"
        autoOpen={advancedAutoOpen}
      >
        <SchemeCardsSection
          builtin={builtin}
          onApplied={syncDraftAfterSchemeApply}
          downloadModel={(id) => modelAct(id, "下载模型", () => voiceApi.localDownload(id))}
        />
        <div id="voice-local-models" className="voice-stack">
        {/* n109 / n181：上半区只放多选一的主判停引擎（及备选引擎折叠），下半区用独立框体归拢配合主判停运行的附加插件 */}
        <div className="voice-local-group" id="voice-local-group-vad">
          {renderHead(
            layout.vadMain,
            "拾音判停（主引擎）",
            true,
            "replace",
            form.vad ? (
              <>
                {" · "}
                <button
                  type="button"
                  className="voice-link-btn"
                  onClick={() => focusMixSelect("vad")}
                  id="voice-local-vad-use-energy"
                  title="想改用内置能量判停（免下载），到顶部链路栏第 1 栏下拉里选"
                >
                  去顶部改判停
                </button>
              </>
            ) : null,
          )}
          <p className="voice-muted voice-role-note" id="voice-local-vad-legend">
            主判停决定“怎么听出你说完了”，同时只用一个（推荐 Silero VAD v6.2）；下方「判停附加插件」配合主判停一起工作。
          </p>
          {vadNote?.scope === "engine" && (
            <div
              className={`voice-hint ${VAD_NOTE_CLASS[vadNote.tone] || "voice-hint--ok"}`}
              id="voice-local-vad-action-note"
              role={vadNote.tone === "bad" ? "alert" : "status"}
            >
              {vadNote.text}
            </div>
          )}
          {layout.vadMain.models.length > 0 && renderTable(layout.vadMain)}
          {layout.vadMore.models.length > 0 && (
            <details
              className="voice-local-more"
              id="voice-local-vad-alt"
              open={vadAltOpen}
              onToggle={(e) => setVadAltOverride(e.currentTarget.open)}
            >
              <summary>
                换用其他判停引擎（与上方主引擎多选一，平时不用换）
                <small>旧版 Silero VAD、TEN-VAD：切换后会顶替当前主判停，不能同时运行</small>
              </summary>
              <div className="voice-local-group" id="voice-local-group-vad-more">
                {renderHead(layout.vadMore, "备选主判停引擎", false, "replace")}
                <p className="voice-muted voice-role-note">下载后到顶部链路栏第 1 栏下拉里选用；平时保持推荐的 Silero VAD v6.2 即可。</p>
                {renderTable(layout.vadMore)}
              </div>
            </details>
          )}
          {layout.addons.length > 0 && (
            <div className="voice-local-addons-box" id="voice-local-vad-addons">
              <div className="voice-field-head">
                <b>
                  判停附加插件
                  <span className="ob-pill ob-pill--ok voice-tag" style={{ marginLeft: 6, verticalAlign: "1px" }}>
                    配合主判停一起用
                  </span>
                </b>
                <span className="voice-muted">
                  {activeAddonTitles.length > 0 ? `已开启：${activeAddonTitles.join("、")}` : "当前未开启（按需勾选）"}
                </span>
              </div>
              <p className="voice-muted voice-role-note" id="voice-local-addons-legend">
                挂在上方主判停上协同工作，不会替换主判停；点开关即自动保存生效。
              </p>
              {vadNote?.scope === "addon" && (
                <div
                  className={`voice-hint ${VAD_NOTE_CLASS[vadNote.tone] || "voice-hint--ok"}`}
                  id="voice-local-vad-action-note"
                  role={vadNote.tone === "bad" ? "alert" : "status"}
                >
                  {vadNote.text}
                </div>
              )}
              {layout.addons.map((item) => (
                <div className="voice-local-addon" key={item.kind} id={`voice-local-group-${item.kind}`}>
                  {renderHead(item, item.title, true, "addon")}
                  {renderNote(item.kind)}
                  {renderToggle(item)}
                  {renderTable(item)}
                </div>
              ))}
            </div>
          )}
        </div>
        {renderOther("asr")}
        {models.filter((model) => model.kind === "jev").length > 0 && (
          <div className="voice-local-group" id="voice-local-group-jev">
            <div className="voice-field-head">
              <b>Jev 前置粗筛模型包（OneJev / Laya）</b>
              <span className="voice-muted">
                {form.jev_filter_enabled && isLocalJevModel(form.jev_model)
                  ? `当前选用：${models.find((m) => m.id === canonicalLocalJevModel(form.jev_model))?.label || form.jev_model}`
                  : form.jev_filter_enabled
                    ? `顶部使用：云端 Jev（${form.jev_model}）`
                    : "顶部未启用（下载后在顶部第 3 栏选用）"}
                {" · "}
                <button
                  type="button"
                  className="voice-link-btn"
                  onClick={() => focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev")}
                  id="voice-local-jev-goto"
                  title="Jev 的开关、云端密钥、细项都在“模型”标签的 Jev 组里；这里只管模型包下载"
                >
                  去 Jev 设置
                </button>
              </span>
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
                        className="btn btn-ghost"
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
                        className="btn btn-ghost"
                        disabled={layaSetupLocked}
                        onClick={() => modelAct("laya-setup", "取消准备", () => voiceApi.localLayaSetup("cancel"))}
                        id="voice-local-laya-setup-cancel"
                      >
                        <X size={13} /> 取消准备
                      </button>
                    )}
                  </span>
                )}
              </div>
            )}
            <div className="ob-tbl voice-tbl">
              <table>
                <thead>
                  <tr>
                    <th>Jev 决策模型</th>
                    <th>大小</th>
                    <th>状态</th>
                    <th>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {models
                    .filter((model) => model.kind === "jev")
                    .map((model) => {
                      const view = localModelView(model);
                      const chosen = Boolean(
                        form.jev_filter_enabled && canonicalLocalJevModel(form.jev_model) === model.id,
                      );
                      const isOneJevRow = model.id !== "laya_multilingual";
                      const handleDownloadJev = async () => {
                        setPending((prev) => ({ ...prev, [model.id]: "下载模型" }));
                        try {
                          // Laya：运行环境没准备好时后端会同时在后台自动准备（2026-11-07）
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
                              }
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
                      };
                      return (
                        <tr key={model.id} id={`voice-local-row-${model.id}`} className={chosen ? "on" : ""}>
                          <td className="voice-model-cell">
                            <div className="voice-model-name">
                              <b>{model.label}</b>
                              {chosen && <span className="ob-pill ob-pill--ok voice-tag">当前选用</span>}
                              <span className="ob-pill ob-pill--info voice-tag">
                                {isOneJevRow ? "免 Python" : "需 Python 环境"}
                              </span>
                            </div>
                            <div className="ob-sub">{model.note}</div>
                          </td>
                          <td className="mono voice-size">{formatBytes(model.size)}</td>
                          <td className="voice-status">
                            <span className={`ob-pill ${TONE_CLASS[view.tone]}`}>{view.text}</span>
                            {view.detail && <div className="ob-sub voice-bad">{view.detail}</div>}
                            {view.percent !== null && (
                              <div className="voice-progress" aria-hidden="true">
                                <span style={{ width: `${view.percent}%` }} />
                              </div>
                            )}
                          </td>
                          <td>
                            <span className="voice-actions">
                              {repairRuntime(model, view)}
                              {view.canDownload && (
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  disabled={modelLocked(model.id)}
                                  onClick={handleDownloadJev}
                                  id={`voice-local-download-${model.id}`}
                                >
                                  <Download size={13} /> 下载
                                </button>
                              )}
                              {view.canCancel && (
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  disabled={modelLocked(model.id)}
                                  onClick={() => modelAct(model.id, "取消下载", () => voiceApi.localCancel(model.id))}
                                  id={`voice-local-cancel-${model.id}`}
                                >
                                  <X size={13} /> 取消
                                </button>
                              )}
                              {view.canDelete && (
                                <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => remove(model)} id={`voice-local-delete-${model.id}`}>
                                  <Trash2 size={13} /> 删除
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
          </div>
        )}
        {/* 第 4 栏大模型没有断网可用的本地模型，这里只有 Colab T4 联动（它同时接管大模型、看图与合成） */}
        <ColabBridgeSection builtin={builtin} />
        {renderOther("tts")}
        {renderOther("vision")}
        {models.filter((model) => model.kind === "speaker").map((model) => {
          const view = localModelView(model);
          return (
            <div className="voice-local-group" key={model.id}>
              <b>{model.label}</b>
              <p className="voice-muted">
                {model.note} {formatBytes(model.size)} · {view.text}
                {view.detail ? ` · ${view.detail}` : ""}
              </p>
              <span className="voice-actions">
                {view.canDownload && <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => modelAct(model.id, "下载声纹模型", () => voiceApi.localDownload(model.id))}>下载声纹模型</button>}
                {view.canCancel && <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => modelAct(model.id, "取消声纹下载", () => voiceApi.localCancel(model.id))}>取消下载</button>}
                {view.canDelete && <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => remove(model)}>删除模型</button>}
              </span>
            </div>
          );
        })}
        {/* 2026-11-24 n111：小智全量补字库不是可选模型，内置服务启动后自动下载、下好即生效，界面不列出（用户决定） */}
        <div className="voice-form-grid">
          <label className="voice-wide">
            <span>模型下载地址（留空用官方地址，支持镜像，下载均校验 SHA-256）</span>
            <input className="text-input mono" value={form.mirror} placeholder={local.default_mirror || ""} onChange={(e) => update("mirror", e.target.value)} spellCheck="false" autoComplete="off" />
            {local.models_dir && <small className="voice-muted mono">本地模型存放目录：{local.models_dir}</small>}
          </label>
        </div>
        {groupDirty && error && <div className="voice-hint voice-hint--bad">{error}</div>}
        {/* B3：同一组里有点选即存的（附加插件、音色、备用模型）和要点保存的（语速、下载地址），在保存栏旁说清 */}
        <p className="voice-muted" id="voice-local-save-hint">
          判停附加插件、音色、备用模型点选即生效；语速和下载地址要点「保存本地模型设置」。
        </p>
        <SaveBar id="voice-local-save" target="本地模型设置" dirty={groupDirty} busy={Boolean(busy)} saving={busy === "local-save-本地模型设置"} blocked={error ? "请先改正上面的错误" : ""} result={result} onSave={() => group.save("本地模型设置")} />
        </div>
      </AdvancedFold>
      <LocalTtsVoicesModal
          visible={Boolean(ttsVoicesModalModel)}
          modelId={ttsVoicesModalModel?.id || ""}
          modelLabel={ttsVoicesModalModel?.label || ""}
          currentTtsOn={Boolean(baseline.tts)}
          currentModelId={baseline.tts_model || ""}
          currentSpeaker={baseline.tts_speaker ?? null}
          onApplyVoice={applyVoiceFromModal}
          onDownloadModel={(targetId) => modelAct(targetId, "下载模型", () => voiceApi.localDownload(targetId))}
          onClose={() => setTtsVoicesModalModel(null)}
        />
    </VoiceGroup>
  );
}
