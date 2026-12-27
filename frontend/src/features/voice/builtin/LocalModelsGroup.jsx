import React from "react";
import { ChevronRight, Download, X } from "lucide-react";
import { Button, Check, Chip, Field, LinkButton, Warn } from "../../../ui/index.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { focusVoiceGroup } from "../../../ui/VoiceLayout.jsx";
import { LocalTtsVoicesModal } from "../LocalTtsVoicesModal.jsx";
import { canEnableAfterDownload, downloadAndEnable, liveModel } from "./enableAfterDownload.jsx";
import {
  formatBytes,
  isAudioCppTtsModel,
  isSpeechTtsModel,
  localAddonPrereqNote,
} from "../../../shared/voice/voiceState.js";
import { ModelSaveBar, ModelSectionGroup } from "./ModelSectionGroup.jsx";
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

/** 本地模型与磁盘（版本三）：磁盘占比条、推荐安装、一键方案、分类芯片、平铺模型表与折叠可下载区。 */
export function LocalModelsGroup({ builtin }) {
  const { busy } = builtin;
  const m = useLocalModelsManager(builtin);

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
    <ModelSectionGroup id="local-models" title="本地模型与磁盘" summary={groupSummary} dirty={m.groupDirty}>
      <div className="m-vm-stack" id="voice-local-default">
        {!m.local.helper_found ? (
          <Warn tone="warn">
            没有找到本地模型程序 moss-voice-local（应与 MOSS 放在同一目录）。可以先下载模型，但打开本地开关后内置服务将无法启动。
          </Warn>
        ) : null}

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
          <span className="m-vm-muted">
            {m.recView.installed ? "在上方「换成推荐模型」或下方方案条一键启用。" : "也可直接在下方套用任意一套方案。"}
          </span>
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

        {m.primaryRows.length > 0 ? (
          <LocalModelsTable rows={m.primaryRows} tableId="voice-local-installed-table" {...tableSharedProps} />
        ) : (
          <p className="m-vm-muted">当前分类下还没有已安装的模型，可展开下方列表下载。</p>
        )}

        {m.downloadableRows.length > 0 ? (
          <details
            className="m-vm-details"
            id="voice-local-avail-fold"
            open={m.availOpen}
            onToggle={(e) => m.setAvailOpen(Boolean(e.currentTarget.open))}
          >
            <summary>
              <Download size={14} className="m-acc" aria-hidden="true" />
              <span>还可以下载的模型</span>
              <span className="m-vm-tag">{m.downloadableRows.length} 个</span>
              <span className="m-vm-muted m-vm-push">{m.availOpen ? "收起列表" : "展开查看"}</span>
              <ChevronRight size={14} className="m-vm-details-chev" aria-hidden="true" />
            </summary>
            <div className="m-vm-details-body">
              <LocalModelsTable rows={m.downloadableRows} tableId="voice-local-available-table" {...tableSharedProps} />
            </div>
          </details>
        ) : null}

        {m.layout.addons.length > 0 ? (
          <div className="m-vm-flat-section" id="voice-local-vad-addons">
            <div className="m-vm-field-head">
              <span className="m-vm-inline">
                <b>判停附加插件</b>
                <span className="m-vm-tag is-ok" data-role="addon">可叠加</span>
              </span>
              <span className="m-vm-muted">挂在本地主判停上协同工作，勾选后自动保存</span>
            </div>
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
                    跑在本地主判停上，机器轰鸣时也能听清“停 / 退下”这类短命令；要先启用本地主判停。
                  </p>
                  {prereq ? (
                    <Warn tone="warn" id={`voice-local-${item.kind}-prereq`}>{prereq}</Warn>
                  ) : null}
                </div>
              );
            })}
          </div>
        ) : null}

        {hasJevModels && (m.local.onejev_env?.summary || m.jevRuntime || m.layaSetup) ? (
          <div className="m-vm-flat-section" id="voice-local-group-jev">
            <div className="m-vm-field-head">
              <b>Jev 本机运行环境</b>
              <LinkButton
                onClick={() => focusVoiceGroup("builtin-model-jev", "voice-group-builtin-model-jev")}
                id="voice-local-jev-goto"
              >
                去 Jev 设置
              </LinkButton>
            </div>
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
          </div>
        ) : null}

        {hasTtsModels ? (
          <div className="m-vm-flat-section" id="voice-local-group-tts">
            <div className="m-vm-field-head">
              <b>本地合成音色与语速</b>
              <span className="m-vm-muted">音色选好即保存，语速改完点底部保存</span>
            </div>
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
              onBrowse={() => {
                const target =
                  m.models.find((item) => item.kind === "tts" && item.id === m.form.tts_model)
                  || m.models.find((item) => item.kind === "tts");
                if (target) m.setTtsVoicesModalModel(target);
              }}
            />
          </div>
        ) : null}

        <ColabBridgeSection builtin={builtin} />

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
          {m.showFooterEditor ? (
            <div id="voice-local-footer-editor">
              <Field
                type="text"
                label="模型下载地址（留空用官方地址，支持镜像，下载均校验 SHA-256）"
                inputClassName="m-mono"
                value={m.form.mirror}
                placeholder={m.local.default_mirror || ""}
                hint={m.local.models_dir ? `本地模型存放目录：${m.local.models_dir}` : null}
                onChange={(val) => m.update("mirror", val)}
                spellCheck="false"
                autoComplete="off"
                id="voice-local-mirror-input"
              />
            </div>
          ) : null}
        </div>

        {m.groupDirty && m.error ? <Warn tone="error">{m.error}</Warn> : null}
        <p className="m-vm-muted" id="voice-local-save-hint">
          判停附加插件、音色、备用模型点选即生效；语速和下载地址要点「保存本地模型设置」。
        </p>
        <ModelSaveBar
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
    </ModelSectionGroup>
  );
}
