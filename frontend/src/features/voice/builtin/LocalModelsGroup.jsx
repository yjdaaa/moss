import React, { useEffect, useRef, useState } from "react";
import { ChevronRight, Download, X } from "lucide-react";
import { Button, Check, Chip, Field, LinkButton, Warn } from "../../../ui/index.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { SaveBar, VoiceGroup, focusVoiceGroup } from "../../../ui/VoiceLayout.jsx";
import { LocalTtsVoicesModal } from "../LocalTtsVoicesModal.jsx";
import { canEnableAfterDownload, downloadAndEnable, liveModel } from "./enableAfterDownload.jsx";
import {
  QWEN3_TTS_1_7B_SPEED_OPTIONS,
  formatBytes,
  isAudioCppTtsModel,
  isSpeechTtsModel,
  localAddonPrereqNote,
  localModelSettingsError,
  localTtsSpeedFixed,
  normalizeQwen3Tts17bSpeed,
} from "../../../shared/voice/voiceState.js";
import { ColabBridgeSection } from "./ColabBridgeSection.jsx";
import { LocalTtsSettings } from "./LocalTtsSettings.jsx";
import { SchemeCardsSection } from "./SchemeCardsSection.jsx";
import { LocalModelsTable } from "./LocalModelsTable.jsx";
import { FILTER_CHIPS, bucketKind, useLocalModelsManager } from "./useLocalModelsManager.js";
import "./builtinModels.css";

function formatDiskSummary(bytes) {
  const value = Number(bytes) || 0;
  if (value >= 1024 * 1024 * 1024) return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  return formatBytes(value);
}

function formatSpeedSummary(form, ttsModel) {
  if (!ttsModel || localTtsSpeedFixed(ttsModel)) return "";
  if (form.tts_model === "qwen3_tts_1_7b") {
    const val = normalizeQwen3Tts17bSpeed(form.tts_speed);
    const opt = QWEN3_TTS_1_7B_SPEED_OPTIONS.find((item) => item.value === val);
    return opt ? opt.label.replace(/（.*）/, "") : "标准语速";
  }
  const num = Number(form.tts_speed);
  if (!Number.isFinite(num)) return "";
  const fixed = Number.isInteger(num) ? num.toFixed(1) : String(Number(num.toFixed(2)));
  return `${fixed} 倍`;
}

function buildTtsFoldSummary({ form, baseline, models, voices, local, speakerName, trialError }) {
  const ttsModel = models.find((item) => item.kind === "tts" && item.id === form.tts_model) || null;
  const isCloneModel = isAudioCppTtsModel(ttsModel);
  const cloneRef = local?.tts_clone_ref || null;
  const cloneConfigured = Boolean(cloneRef?.configured);
  const settingsErr = localModelSettingsError({ ...form, mirror: "" }, models);
  if (settingsErr) return { tone: "bad", text: settingsErr };
  if (trialError) return { tone: "bad", text: trialError };
  if (form.tts_speed !== baseline.tts_speed) return { tone: "warn", text: "有未保存的语速" };
  if (form.tts_speaker !== baseline.tts_speaker) return { tone: "warn", text: "有未保存的音色" };
  if (isCloneModel && !cloneConfigured) return { tone: "warn", text: "未上传参考录音" };
  if (form.tts && ttsModel && !ttsModel.installed) return { tone: "warn", text: "所选合成模型未下载" };
  if (isCloneModel) return { tone: "", text: cloneRef?.file_name || "已设参考录音" };
  const speakerLabel = voices ? (speakerName || `#${form.tts_speaker}`) : "";
  const speedLabel = formatSpeedSummary(form, ttsModel);
  const text = [speakerLabel, speedLabel].filter(Boolean).join(" · ") || ttsModel?.label || "默认";
  return { tone: "", text };
}

function buildAddonFoldSummary({ addons, form, models, vadNote }) {
  if (vadNote?.scope === "addon" && (vadNote.tone === "bad" || vadNote.tone === "warn")) {
    return { tone: vadNote.tone, text: vadNote.text };
  }
  const enabled = addons.filter((item) => Boolean(form[item.kind]));
  for (const item of enabled) {
    if (localAddonPrereqNote(item.kind, form, models)) {
      return {
        tone: "warn",
        text: item.kind === "kws" && !form.vad ? "缺前提：需先启用本地主判停" : "缺模型：尚未下载",
      };
    }
  }
  return { tone: "", text: enabled.length > 0 ? "已启用" : "未启用" };
}

function buildJevFoldSummary({ jevRuntime, layaSetup, onejevEnv, hwAccelText }) {
  const bads = [
    jevRuntime?.tone === "bad" ? jevRuntime.text : "",
    layaSetup?.tone === "bad" ? layaSetup.text : "",
  ].filter(Boolean);
  if (bads.length > 0) return { tone: "bad", text: bads.join(" · ") };

  const warns = [
    jevRuntime?.tone === "warn" ? jevRuntime.text : "",
    layaSetup?.tone === "warn" ? (layaSetup.text || "尚未准备 Laya 运行环境") : "",
    layaSetup?.tone === "info" ? layaSetup.text : "",
  ].filter(Boolean);
  if (warns.length > 0) return { tone: "warn", text: warns.join(" · ") };

  const text = jevRuntime?.text || onejevEnv?.accelerator_label || hwAccelText || "已就绪";
  return { tone: "", text };
}

function buildDiskFoldSummary({ installedModels, totalInstalledBytes, form, mirrorDirty }) {
  const mirrorTrimmed = String(form.mirror || "").trim();
  const mirrorBad = Boolean(mirrorTrimmed && (!/^https?:\/\//i.test(mirrorTrimmed) || /\s/.test(mirrorTrimmed)));
  if (mirrorBad) return { tone: "bad", text: "下载地址须以 http:// 或 https:// 开头" };
  if (mirrorDirty) return { tone: "warn", text: "有未保存的下载地址" };
  const suffix = mirrorTrimmed ? " · 自定义镜像" : "";
  if (installedModels.length > 0) {
    return { tone: "", text: `已装 ${installedModels.length} 个，占 ${formatDiskSummary(totalInstalledBytes)}${suffix}` };
  }
  return { tone: "", text: `尚未安装${suffix}` };
}

function FoldSummary({ title, value, tone = "", valueId = undefined }) {
  return (
    <summary className="m-vm-fold-summary">
      <span className="m-vm-fold-title">{title}</span>
      <span
        className={`m-vm-fold-val${tone ? ` is-${tone}` : ""}`}
        id={valueId}
        title={value}
      >
        {value}
      </span>
      <ChevronRight size={14} className="m-vm-details-chev" aria-hidden="true" />
    </summary>
  );
}

/** 本地模型与磁盘（版本三）：首眼仅展示推荐/方案与已安装模型，其余六块统一折叠行收口。 */
export function LocalModelsGroup({ builtin }) {
  const { busy } = builtin;
  const m = useLocalModelsManager(builtin);
  const availFoldRef = useRef(null);
  const pendingAvailRevealRef = useRef(m.availRevealSeq > 0);
  const [speakerName, setSpeakerName] = useState("");
  const [ttsTrialError, setTtsTrialError] = useState("");

  useEffect(() => {
    if (m.availRevealSeq > 0) pendingAvailRevealRef.current = true;
    if (pendingAvailRevealRef.current && availFoldRef.current) {
      availFoldRef.current.open = true;
      pendingAvailRevealRef.current = false;
    }
  }, [m.availRevealSeq, m.downloadableRows.length]);

  const hasJevModels = m.managedModels.some((item) => item.kind === "jev");
  const hasTtsModels = m.managedModels.some((item) => item.kind === "tts");
  const on = [
    ...m.groups.filter((item) => m.baseline[item.kind]).map((item) => item.title),
    ...(m.colabActive ? ["Colab T4 联动"] : []),
  ];
  const groupSummary = m.installedModels.length
    ? `已装 ${m.installedModels.length} 个 · 占 ${formatDiskSummary(m.totalInstalledBytes)}${on.length ? ` · 已开启 ${on.join("、")}` : ""}`
    : on.length
      ? `已开启：${on.join("、")}`
      : "未开启";

  const showSpeechHint =
    hasTtsModels
    && m.managedModels.some((item) => item.kind === "tts" && isSpeechTtsModel(item) && (item.id === m.form.tts_model || item.installed))
    && Boolean(m.local.speech_env?.summary);
  const showAudioCppHint =
    hasTtsModels
    && m.managedModels.some((item) => item.kind === "tts" && isAudioCppTtsModel(item) && (item.id === m.form.tts_model || item.installed))
    && Boolean(m.local.audiocpp_env?.summary);

  const hiddenFailedModels = m.kindFilter === "all"
    ? []
    : m.managedModels.filter((item) => bucketKind(item.kind) !== m.kindFilter && (item.progress?.state === "failed" || item.runtime_missing));

  const ttsSummary = buildTtsFoldSummary({
    form: m.form,
    baseline: m.baseline,
    models: m.models,
    voices: m.voices,
    local: m.local,
    speakerName,
    trialError: ttsTrialError,
  });
  const addonSummary = buildAddonFoldSummary({
    addons: m.layout.addons,
    form: m.form,
    models: m.models,
    vadNote: m.vadNote,
  });
  const jevSummary = buildJevFoldSummary({
    jevRuntime: m.jevRuntime,
    layaSetup: m.layaSetup,
    onejevEnv: m.local.onejev_env,
    hwAccelText: m.hwAccelText,
  });
  const diskSummary = buildDiskFoldSummary({
    installedModels: m.installedModels,
    totalInstalledBytes: m.totalInstalledBytes,
    form: m.form,
    mirrorDirty: m.mirrorDirty,
  });

  const applyVoiceFromModal = (targetModelId, speakerId, speakerItem) => m.saveVoice(targetModelId, speakerId, speakerItem);

  const tableSharedProps = {
    form: m.form,
    local: m.local,
    fallbackTtsModel: m.fallbackTtsModel,
    isModelChosen: m.isModelChosen,
    modelLocked: m.modelLocked,
    onOpenVoices: (model) => m.setTtsVoicesModalModel(model),
    onActivate: m.activateLocalModel,
    onPickFallback: m.pickFallbackTts,
    onDownload: m.handleDownloadModel,
    onCancel: (model) => m.modelAct(model.id, "取消下载", () => voiceApi.localCancel(model.id)),
    onRepairRuntime: (model) => m.modelAct(model.id, "准备推理组件", () => voiceApi.localDownload(`${model.id}:runtime`)),
    onDelete: m.remove,
  };

  return (
    <VoiceGroup id="local-models" title="本地模型与磁盘" summary={groupSummary} dirty={m.groupDirty}>
      <div className="m-vm-stack" id="voice-local-default">
        {!m.local.helper_found ? (
          <Warn tone="warn" id="voice-local-helper-missing">
            没有找到本地模型程序 moss-voice-local（应与 MOSS 放在同一目录）。可以先下载模型，但打开本地开关后内置服务将无法启动。
          </Warn>
        ) : null}

        <div className="m-vm-rec-bar" id="voice-local-recommended">
          <span className={m.recView.installed ? "m-vm-ok" : ""} id="voice-local-recommended-status" role="status">
            {m.recView.installed ? "✓ " : ""}
            {m.recView.text}
          </span>
          {m.recView.ready && !m.recView.installed ? (
            <Button
              variant="pri"
              size="sm"
              icon={<Download size={12} aria-hidden="true" />}
              disabled={Boolean(busy) || m.recView.downloading || m.recView.toStart.length === 0}
              onClick={() => void m.installRecommended()}
              id="voice-local-install-recommended"
            >
              {m.recView.buttonLabel}
            </Button>
          ) : null}
          {m.recView.failedText ? (
            <span className="m-vm-bad" role="alert" id="voice-local-recommended-error">
              {m.recView.failedText}
            </span>
          ) : null}
        </div>

        <SchemeCardsSection
          builtin={builtin}
          onApplied={m.syncDraftAfterSchemeApply}
          downloadModel={(id) => m.modelAct(id, "下载模型", () => voiceApi.localDownload(id))}
        />
      </div>

      <div className="m-vm-stack" id="voice-local-models">
        <div className="m-vm-chip-row" role="group" aria-label="按用途筛选本地模型" id="voice-local-filter-chips">
          {FILTER_CHIPS.map((chip) => {
            const count = chip.key === "all"
              ? m.managedModels.length
              : m.managedModels.filter((item) => bucketKind(item.kind) === chip.key).length;
            if (chip.key !== "all" && count === 0) return null;
            const active = m.kindFilter === chip.key;
            return (
              <Chip
                key={chip.key}
                active={active}
                id={`voice-local-chip-${chip.key}`}
                onClick={() => m.setKindFilter(chip.key)}
              >
                {chip.label} {count}
              </Chip>
            );
          })}
        </div>

        {hiddenFailedModels.length > 0 ? (
          <Warn
            tone="error"
            id="voice-local-hidden-error"
            action={<LinkButton onClick={() => m.setKindFilter("all")}>查看全部</LinkButton>}
          >
            其他分类中有 {hiddenFailedModels.length} 个模型下载失败或缺少推理组件。
          </Warn>
        ) : null}

        {m.primaryRows.length > 0 ? (
          <LocalModelsTable rows={m.primaryRows} tableId="voice-local-installed-table" {...tableSharedProps} />
        ) : (
          <p className="m-vm-muted">当前分类暂无已安装模型，可展开下方「还可以下载的模型」获取。</p>
        )}

        <div className="m-vm-folds">
          {m.downloadableRows.length > 0 ? (
            <details
              ref={availFoldRef}
              className="m-vm-details m-vm-fold-row"
              id="voice-local-avail-fold"
            >
              <FoldSummary
                title="还可以下载的模型"
                value={`${m.downloadableRows.length} 个`}
                valueId="voice-local-avail-summary"
              />
              <div className="m-vm-details-body">
                <LocalModelsTable rows={m.downloadableRows} tableId="voice-local-available-table" {...tableSharedProps} />
              </div>
            </details>
          ) : null}

          {hasTtsModels ? (
            <details className="m-vm-details m-vm-fold-row" id="voice-local-group-tts">
              <FoldSummary
                title="音色与语速"
                value={ttsSummary.text}
                tone={ttsSummary.tone}
                valueId="voice-local-tts-summary"
              />
              <div className="m-vm-details-body">
                {showSpeechHint ? (
                  <Warn tone="info" id="voice-local-speech-env-hint">
                    Qwen3-TTS 本机运行时（speech.cpp）：{m.local.speech_env.summary}
                  </Warn>
                ) : null}
                {showAudioCppHint ? (
                  <Warn tone="info" id="voice-local-audiocpp-env-hint">
                    Qwen3-TTS 离线克隆引擎（audio.cpp）：{m.local.audiocpp_env.summary}
                  </Warn>
                ) : null}
                <LocalTtsSettings
                  form={m.form}
                  update={m.update}
                  models={m.models}
                  voices={m.voices}
                  local={m.local}
                  onPickSpeaker={m.pickSpeaker}
                  speakerSaving={Boolean(busy)}
                  onSpeakerNameChange={setSpeakerName}
                  onTrialErrorChange={setTtsTrialError}
                  onBrowse={() => {
                    const target =
                      m.models.find((item) => item.kind === "tts" && item.id === m.form.tts_model)
                      || m.models.find((item) => item.kind === "tts");
                    if (target) m.setTtsVoicesModalModel(target);
                  }}
                />
              </div>
            </details>
          ) : null}

          {m.layout.addons.length > 0 ? (
            <details className="m-vm-details m-vm-fold-row" id="voice-local-vad-addons">
              <FoldSummary
                title="判停附加插件"
                value={addonSummary.text}
                tone={addonSummary.tone}
                valueId="voice-local-addons-summary"
              />
              <div className="m-vm-details-body">
                {m.vadNote?.scope === "addon" ? (
                  <Warn
                    tone={m.vadNote.tone === "bad" ? "error" : m.vadNote.tone === "warn" ? "warn" : "info"}
                    id="voice-local-vad-action-note"
                    data-tone={m.vadNote.tone}
                  >
                    {m.vadNote.text}
                  </Warn>
                ) : null}
                {m.layout.addons.map((item) => {
                  const prereq = localAddonPrereqNote(item.kind, m.form, m.models);
                  return (
                    <div className="m-vm-stack" key={item.kind} id={`voice-local-group-${item.kind}`}>
                      <Check
                        id={`voice-local-${item.kind}-toggle`}
                        label="启用命令词抗噪"
                        checked={Boolean(m.form[item.kind])}
                        disabled={Boolean(busy)}
                        onChange={(checked) => m.toggleAddon(item, checked)}
                      />
                      <p className="m-vm-muted" id={`voice-local-${item.kind}-note`}>
                        机器轰鸣时听清“停 / 退下”等短命令，勾选即存；要先启用本地主判停。
                      </p>
                      {prereq ? (
                        <Warn tone="warn" id={`voice-local-${item.kind}-prereq`}>{prereq}</Warn>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            </details>
          ) : null}

          {hasJevModels && (m.local.onejev_env?.summary || m.jevRuntime || m.layaSetup) ? (
            <details className="m-vm-details m-vm-fold-row" id="voice-local-group-jev">
              <FoldSummary
                title="Jev 本机运行环境"
                value={jevSummary.text}
                tone={jevSummary.tone}
                valueId="voice-local-jev-summary"
              />
              <div className="m-vm-details-body">
                {m.local.onejev_env?.summary ? (
                  <Warn tone="info" id="voice-local-onejev-env-hint">
                    OneJev 1.6 本机硬件加速：{m.local.onejev_env.summary}
                  </Warn>
                ) : null}
                {m.jevRuntime ? (
                  <Warn tone={m.jevRuntime.tone === "bad" ? "error" : m.jevRuntime.tone === "warn" ? "warn" : "info"} id="voice-local-jev-runtime">
                    <div>{m.jevRuntime.text}</div>
                    {m.jevRuntime.detail ? <div className="m-vm-muted">{m.jevRuntime.detail}</div> : null}
                  </Warn>
                ) : null}
                {m.layaSetup ? (
                  <Warn tone={m.layaSetup.tone === "bad" ? "error" : m.layaSetup.tone === "warn" ? "warn" : "info"} id="voice-local-laya-setup">
                    <div>{m.layaSetup.text}</div>
                    {m.layaSetup.detail ? <div className="m-vm-muted m-mono">{m.layaSetup.detail}</div> : null}
                    {(m.layaSetup.canStart || m.layaSetup.canCancel) ? (
                      <div className="m-vm-actions" style={{ marginTop: 6 }}>
                        {m.layaSetup.canStart ? (
                          <Button
                            variant="sec"
                            size="sm"
                            disabled={m.layaSetupLocked}
                            onClick={() => void m.modelAct("laya-setup", "准备 Laya 运行环境", () => voiceApi.localLayaSetup("start"))}
                            id="voice-local-laya-setup-start"
                          >
                            {m.layaSetup.startLabel}
                          </Button>
                        ) : null}
                        {m.layaSetup.canCancel ? (
                          <Button
                            variant="ghost"
                            size="sm"
                            icon={<X size={12} aria-hidden="true" />}
                            disabled={m.layaSetupLocked}
                            onClick={() => void m.modelAct("laya-setup", "取消准备", () => voiceApi.localLayaSetup("cancel"))}
                            id="voice-local-laya-setup-cancel"
                          >
                            取消准备
                          </Button>
                        ) : null}
                      </div>
                    ) : null}
                  </Warn>
                ) : null}
                <div className="m-vm-inline">
                  <LinkButton
                    onClick={() => focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev")}
                    id="voice-local-jev-goto"
                  >
                    去 Jev 设置
                  </LinkButton>
                </div>
              </div>
            </details>
          ) : null}

          <ColabBridgeSection builtin={builtin} />

          <details className="m-vm-details m-vm-fold-row" id="voice-local-disk-fold">
            <FoldSummary
              title="磁盘与下载位置"
              value={diskSummary.text}
              tone={diskSummary.tone}
              valueId="voice-local-disk-summary"
            />
            <div className="m-vm-details-body">
              <div className="m-vm-disk-wrap" id="voice-local-disk-bar">
                <div className="m-vm-disk-bar" role="img" aria-label="已安装本地模型磁盘占用">
                  {m.diskSegments.length > 0 ? (
                    m.diskSegments.map((seg) => (
                      <span
                        key={seg.key}
                        className={`m-vm-disk-seg-${seg.key}`}
                        style={{ width: `${Math.max(1.5, (seg.bytes / m.totalInstalledBytes) * 100)}%` }}
                        title={`${seg.label} ${formatDiskSummary(seg.bytes)}`}
                      />
                    ))
                  ) : (
                    <span style={{ width: "100%" }} />
                  )}
                </div>
                <div className="m-vm-disk-meta">
                  <div className="m-vm-disk-legend">
                    {m.diskSegments.length > 0 ? (
                      m.diskSegments.map((seg) => (
                        <span key={seg.key} className="m-vm-disk-legend-item">
                          <i className={`m-vm-disk-dot m-vm-disk-seg-${seg.key}`} aria-hidden="true" />
                          {seg.label} {formatDiskSummary(seg.bytes)}
                        </span>
                      ))
                    ) : (
                      <span>本机尚未安装本地模型</span>
                    )}
                  </div>
                  <span id="voice-local-hw-note">{m.hwAccelText}</span>
                </div>
              </div>

              <div className="m-vm-footer-bar" id="voice-local-footer">
                <div className="m-vm-inline">
                  <span>下载源：<b>{m.form.mirror.trim() ? "自定义镜像" : "官方源"}</b></span>
                  <span className="m-vm-muted" aria-hidden="true">·</span>
                  <span>
                    存放目录：<span className="m-mono">{m.local.models_dir || "默认模型目录"}</span>
                  </span>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="m-vm-push"
                    id="voice-local-footer-toggle"
                    aria-expanded={m.showFooterEditor}
                    onClick={() => m.setFooterEditorOpen((prev) => !prev)}
                  >
                    {m.showFooterEditor ? "收起" : "更改"}
                  </Button>
                </div>
                <div id="voice-local-footer-editor" hidden={!m.showFooterEditor}>
                  <Field
                    type="text"
                    label="模型下载地址（留空用官方源，均校验 SHA-256）"
                    inputClassName="m-mono"
                    value={m.form.mirror}
                    placeholder={m.local.default_mirror || ""}
                    onChange={(val) => m.update("mirror", val)}
                    spellCheck="false"
                    autoComplete="off"
                    id="voice-local-mirror-input"
                  />
                </div>
              </div>
            </div>
          </details>
        </div>

        {m.groupDirty && m.error ? <Warn tone="error">{m.error}</Warn> : null}
        <p className="m-vm-muted" id="voice-local-save-hint">
          语速和下载地址改完点下方保存，其余项点选即生效。
        </p>
        <SaveBar
          id="voice-local-save"
          target="本地模型设置"
          dirty={m.groupDirty}
          busy={Boolean(busy)}
          saving={busy === "local-save-本地模型设置"}
          blocked={m.error ? "请先改正上面的错误" : ""}
          result={m.result}
          onSave={() => m.group.save("本地模型设置")}
        />
      </div>

      <LocalTtsVoicesModal
        visible={Boolean(m.ttsVoicesModalModel)}
        modelId={m.ttsVoicesModalModel?.id || ""}
        model={liveModel(builtin.status, m.ttsVoicesModalModel?.id)}
        status={builtin.status}
        setStatus={builtin.setStatus}
        modelLabel={m.ttsVoicesModalModel?.label || ""}
        currentTtsOn={Boolean(m.baseline.tts)}
        currentModelId={m.baseline.tts_model || ""}
        currentSpeaker={m.baseline.tts_speaker ?? null}
        onApplyVoice={applyVoiceFromModal}
        onDownloadModel={(targetId) => m.modelAct(targetId, "下载模型", () => voiceApi.localDownload(targetId))}
        onDownloadAndEnable={canEnableAfterDownload(m.ttsVoicesModalModel) && !m.colabActive
          ? (sp) => downloadAndEnable({
            model: liveModel(builtin.status, m.ttsVoicesModalModel.id),
            speaker: sp.id,
            speakerName: `#${sp.id} ${sp.name}`,
            setStatus: builtin.setStatus,
          })
          : null}
        onClose={() => m.setTtsVoicesModalModel(null)}
      />
    </VoiceGroup>
  );
}
