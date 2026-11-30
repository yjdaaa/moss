import React, { useEffect, useState } from "react";
import { X, Trash2, Download, Volume2 } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { voiceApi } from "../../voiceApi.js";
import { SaveBar, VoiceGroup, setVoiceGroupOpen } from "../VoiceLayout.jsx";
import { LocalTtsVoicesModal } from "../LocalTtsVoicesModal.jsx";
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
  localJevRuntimeView,
  localModelDeleteText,
  localGroupPatch,
  localSettingsForm,
  resolveFallbackTtsModel,
  selectLocalModel,
  selectedVoices,
  voiceErrorText,
} from "../../voiceState.js";
import { restartEffect, TONE_CLASS, LAYA_HINT_CLASS, focusJevSwitch, LOCAL_MORE_REVEAL_EVENT, consumeLocalMoreReveal } from "./shared.js";
import { useLocalGroup } from "./useLocalGroup.js";
import { ColabBridgeSection } from "./ColabBridgeSection.jsx";
import { LocalTtsSettings } from "./LocalTtsSettings.jsx";
import { SchemeCardsSection } from "./SchemeCardsSection.jsx";

/** 本地模型（NV6）：判停、识别、合成各有几个可选模型，每类选一个、可分别下载。 */
export function LocalModelsGroup({ builtin }) {
  const { busy } = builtin;
  // 2026-11-07：下载 / 取消 / 删除按模型各自加锁，点一个模型不再让其他模型的按钮变灰，可同时下载多个
  const [pending, setPending] = useState({});
  // 备选主判停引擎（#voice-local-vad-alt）与更多附加插件（#voice-local-vad-more）拆为两个独立折叠框；
  // 顶部下拉选了收起区里还没下载的备选判停时，自动展开备选主判停折叠框。
  const [vadAltOverride, setVadAltOverride] = useState(() => (consumeLocalMoreReveal() ? true : null));
  const [addonMoreOverride, setAddonMoreOverride] = useState(null);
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
    if (!(await showConfirm(localModelDeleteText(model, models, local), { title: "删除模型？", tone: "warning", danger: true, confirmText: "删除" }))) return;
    await modelAct(model.id, "删除模型", () => voiceApi.localDelete(model.id));
  };
  const layaSetup = layaSetupView(local.laya_setup, local.laya_env);
  const jevRuntime = localJevRuntimeView(local.jev_runtime);
  const layaSetupLocked = modelLocked("laya-setup");
  const [ttsVoicesModalModel, setTtsVoicesModalModel] = useState(null);
  const applyVoiceFromModal = async (targetModelId, speakerId, speakerItem) => {
    builtin.setBusy("local-save-本地合成音色");
    try {
      const next = await voiceApi.localSave({
        tts: true,
        tts_model: targetModelId,
        tts_speaker: Number(speakerId),
      });
      builtin.setStatus(next);
      setDraft((prev) => ({
        ...prev,
        tts: true,
        tts_model: targetModelId,
        tts_speaker: String(speakerId),
      }));
      const text = `已选用 #${speakerId} ${speakerItem?.name || ""}（${speakerItem?.gender_label || ""}）· ${restartEffect(next)}`;
      setResult({ ok: true, text });
      return text;
    } finally {
      builtin.setBusy("");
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
  const addonMoreOpen = addonMoreOverride ?? layout.addonMoreOpen;
  // 就地保存判停/插件在途期间屏蔽乐观草稿触发的整组“未保存”闪烁，但保留 tts_speed / mirror 等真实未保存草稿提示
  const groupDirty = vadInFlightPrev ? formDirty(baseline, { ...form, ...vadInFlightPrev }, LOCAL_MODEL_KEYS) : dirty;
  const isAddon = (kind) => kind === "denoise" || kind === "turn" || kind === "kws";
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
  const switchVadModel = (model) =>
    saveVadPatch(
      { vad: true, vad_model: model.id },
      `local-vad-use-${model.id}`,
      "engine",
      (next) => `已将主判停切换为“${model.label}” · ${restartEffect(next)}`,
    );
  const switchVadToEnergy = () =>
    saveVadPatch(
      { vad: false },
      "local-vad-use-energy",
      "engine",
      (next) => `已切换为内置能量判停（免下载） · ${restartEffect(next)}`,
    );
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
  const pickDenoiseModel = (model) =>
    saveVadPatch(
      { denoise_model: model.id },
      `local-denoise-pick-${model.id}`,
      "addon",
      (next, savedForm, nextModels) => {
        if (!savedForm.denoise) {
          return { tone: "ok", text: `已选中“${model.label}”，勾选上方「启用前端降噪」即可生效` };
        }
        if (localAddonPrereqNote("denoise", savedForm, nextModels)) {
          return { tone: "warn", text: `已切换前端降噪模型为“${model.label}”（满足下方条件后自动生效）` };
        }
        return { tone: "ok", text: `已切换前端降噪模型为“${model.label}” · ${restartEffect(next)}` };
      },
    );
  const groupStatus = (item) => {
    const activeOn = Boolean(form[item.kind]);
    const selected = models.find((model) => model.kind === item.kind && model.id === form[`${item.kind}_model`]);
    if (item.kind === "vision") return "下载后在上方「视觉理解」卡片选用";
    if (isAddon(item.kind)) {
      if (activeOn) return selected?.installed ? `已开启：${selected.label}` : `已开启 ${selected?.label || item.title}（未下载，暂不生效）`;
      if (item.kind === "denoise") return "未开启（实测对识别无明显提升）";
      if (item.kind === "kws") return "未开启（需主判停用本地模型）";
      return "未开启（防长句停顿被抢话）";
    }
    if (activeOn) return selected?.installed ? `当前选用：${selected.label}` : `已选 ${selected?.label || "本地模型"}（未下载）`;
    if (item.kind === "vad") return "当前使用：内置能量判停（免下载）";
    if (item.kind === "tts" && fallbackTtsModel) return `顶部使用：云端（异常兜底：${fallbackTtsModel.label}）`;
    return "顶部使用：云端模型";
  };
  // n111 / n181：主判停引擎标“多选一”，判停附加插件单独分区并标“可叠加”
  const ROLE_TAG = { replace: "多选一", addon: "可叠加" };
  const VAD_NOTE_CLASS = { ok: "voice-hint--ok", warn: "voice-hint--warn", bad: "voice-hint--bad" };
  const ROLE_NOTE = {
    kws: "跑在本地主判停上，机器轰鸣时也能听清“停 / 退下”这类短命令；要先启用本地主判停，可与降噪、语义判停同时开。",
    denoise: "先把声音洗一遍底噪，再交给本地判停和本地识别；可与任何本地判停、本地识别同时开。GTCRN 与 DPDFNet 二选一（表里点「选用」）。",
    turn: "主判停觉得“停嘴了”之后，再按语气判断是不是真说完，没说完就多等半秒防抢话；可与任何主判停同时开（包括能量判停）。",
  };
  const activeAddonTitles = [...layout.addons, ...layout.experiments]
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
          <span>
            {item.kind === "denoise"
              ? "启用前端降噪"
              : item.kind === "kws"
                ? "启用命令词抗噪"
                : "启用语义判停（防长句停顿被抢话）"}
          </span>
        </label>
        {/* n130 / n179：缺前提或未下载模型时勾上也不生效，提前说清楚 */}
        {prereq && (
          <div className="voice-hint voice-hint--warn" id={`voice-local-${item.kind}-prereq`}>
            {prereq}
          </div>
        )}
      </>
    );
  };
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
              // 降噪有两个模型但顶部没有降噪下拉：在表里选用哪一个（2026-11-23 n109，之前 DPDFNet 下载后选不到）
              const pickedDenoise = item.kind === "denoise" && !activeOn && model.id === selectedId;
              const canPickDenoise = item.kind === "denoise" && Boolean(model.installed) && model.id !== selectedId;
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
                      {pickedDenoise && <span className="ob-pill ob-pill--info voice-tag">已选，开启后使用</span>}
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
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => switchVadModel(model)} id={`voice-local-use-vad-${model.id}`}>
                          切换使用
                        </button>
                      )}
                      {canSetFallback && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => pickFallbackTts(model)} id={`voice-local-fallback-${model.id}`}>
                          设为云端兜底
                        </button>
                      )}
                      {canPickDenoise && (
                        <button type="button" className="btn btn-ghost" disabled={modelLocked(model.id)} onClick={() => pickDenoiseModel(model)} id={`voice-local-pick-${model.id}`}>
                          选用
                        </button>
                      )}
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
            onStatus={(next) => next && builtin.setStatus(next)}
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

  return (
    <>
      <SchemeCardsSection builtin={builtin} onApplied={syncDraftAfterSchemeApply} />
      <VoiceGroup id="local-models" title="本地模型与音色" summary={on.length ? `已开启：${on.join("、")}` : "未开启"} dirty={groupDirty}>
      <div id="voice-local-models" className="voice-stack">
        {!local.helper_found && (
          <div className="voice-hint voice-hint--warn">没有找到本地模型程序 moss-voice-local（应与 MOSS 放在同一目录）。可以先下载模型，但打开本地开关后内置服务将无法启动。</div>
        )}
        <p className="voice-muted">
          断网可用的本地模型在这里下载和管理，按上方「当前语音链路」的顺序排列；启用哪个模型在上方下拉框切换，选了还没下载的模型会直接跳到这里它那一行。
        </p>
        {/* n109 / n181：上半区只放多选一的主判停引擎（及备选引擎折叠），下半区用独立框体归拢配合主判停运行的附加插件 */}
        <div className="voice-local-group" id="voice-local-group-vad">
          {renderHead(
            layout.vadMain,
            "1. 拾音判停（主引擎）",
            true,
            "replace",
            form.vad ? (
              <>
                {" · "}
                <button
                  type="button"
                  className="voice-link-btn"
                  disabled={Boolean(busy)}
                  onClick={switchVadToEnergy}
                  id="voice-local-vad-use-energy"
                >
                  改用内置能量判停
                </button>
              </>
            ) : null,
          )}
          <p className="voice-muted voice-role-note" id="voice-local-vad-legend">
            主判停决定“怎么听出你说完了”，同时只用一个（推荐 Silero VAD v6.2）；下方「判停附加插件」配合主判停一起工作，可以同时开启。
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
                <p className="voice-muted voice-role-note">下载后点行内「切换使用」即可替换上方主判停；平时保持推荐的 Silero VAD v6.2 即可。</p>
                {renderTable(layout.vadMore)}
              </div>
            </details>
          )}
          {(layout.addons.length > 0 || layout.experiments.length > 0) && (
            <div className="voice-local-addons-box" id="voice-local-vad-addons">
              <div className="voice-field-head">
                <b>
                  判停附加插件
                  <span className="ob-pill ob-pill--ok voice-tag" style={{ marginLeft: 6, verticalAlign: "1px" }}>
                    配合主判停一起用 · 可多选
                  </span>
                </b>
                <span className="voice-muted">
                  {activeAddonTitles.length > 0 ? `已开启：${activeAddonTitles.join("、")}` : "当前全部关闭（按需勾选）"}
                </span>
              </div>
              <p className="voice-muted voice-role-note" id="voice-local-addons-legend">
                挂在上方主判停前后协同工作，不会替换主判停；点开关或「选用」即自动保存生效。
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
              {layout.experiments.length > 0 && (
                <details
                  className="voice-local-more"
                  id="voice-local-vad-more"
                  open={addonMoreOpen}
                  onToggle={(e) => setAddonMoreOverride(e.currentTarget.open)}
                >
                  <summary>
                    更多附加插件：前端降噪、语义判停（配合主判停使用，一般不用开）
                    <small>长句停顿老被抢话可开「语义判停」；安静环境下「前端降噪」实测无明显提升</small>
                  </summary>
                  {layout.experiments.map((item) => (
                    <div className="voice-local-addon" key={item.kind} id={`voice-local-group-${item.kind}`}>
                      {renderHead(item, item.title, true, "addon")}
                      {renderNote(item.kind)}
                      {renderToggle(item)}
                      {renderTable(item)}
                    </div>
                  ))}
                </details>
              )}
            </div>
          )}
        </div>
        {renderOther("asr", "2. ")}
        {models.filter((model) => model.kind === "jev").length > 0 && (
          <div className="voice-local-group" id="voice-local-group-jev">
            <div className="voice-field-head">
              <b>3. Jev 前置粗筛模型包（OneJev / Laya）</b>
              <span className="voice-muted">
                {form.jev_filter_enabled && isLocalJevModel(form.jev_model)
                  ? `当前选用：${models.find((m) => m.id === canonicalLocalJevModel(form.jev_model))?.label || form.jev_model}`
                  : form.jev_filter_enabled
                    ? `顶部使用：云端 Jev（${form.jev_model}）`
                    : "顶部未启用（下载后在顶部第 3 栏选用）"}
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
                              {/* n69：和其他本地模型一样只在顶部下拉里选用，这里不再另设“选用”按钮写同一个开关 */}
                              {Boolean(model.installed) && !chosen && (
                                <button
                                  type="button"
                                  className="voice-link-btn"
                                  onClick={focusJevSwitch}
                                  title="Jev 用哪个模型只在本页顶部第 3 栏“Jev 前置粗筛”下拉里切换"
                                  id={`voice-local-pick-${model.id}`}
                                >
                                  去顶部选用
                                </button>
                              )}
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
        {renderOther("tts", "5. ")}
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
        <SaveBar id="voice-local-save" target="本地模型设置" dirty={groupDirty} busy={Boolean(busy)} saving={busy === "local-save-本地模型设置"} blocked={error ? "请先改正上面的错误" : ""} result={result} onSave={() => group.save("本地模型设置")} />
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
      </div>
    </VoiceGroup>
    </>
  );
}
