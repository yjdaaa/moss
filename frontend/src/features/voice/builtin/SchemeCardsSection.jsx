import React from "react";
import { VoiceGroup } from "../../../ui/VoiceLayout.jsx";
import { ChevronRight, Download, KeyRound } from "lucide-react";
import { Button, LinkButton, Warn } from "../../../ui/index.js";
import { openKeyManagerDrawer } from "../../../shared/ai/aiRegistryStore.js";
import { selectedSourceLabel } from "../../../shared/ai/slotSourceState.js";
import { VOICE_SCHEME_CARDS, formatBytes } from "../../../shared/voice/voiceState.js";
import { focusBuiltinModelGroup } from "./BuiltinModelGroup.jsx";
import { voiceIdleReason } from "./shared.js";
import { QUICK_HYBRID_PRESETS, useVoiceSchemes } from "./useVoiceSchemes.js";
import "./builtinModels.css";

/**
 * 一键套用方案（版本三）：
 * - 上层：3 个大卡片选整套搭配（全本地 / 本机+云端+免费朗读 / 全云端），缺本地模型自动下载、缺密钥原地引导；
 * - 下层：折叠的「只换本机的判停、识别和合成（4 套）」，保留下载并套用、试跑与真机实测耗时。
 */
export function SchemeCardsSection({ builtin, onApplied, downloadModel }) {
  const { status, busy } = builtin;
  const schemes = useVoiceSchemes({ builtin, onApplied, downloadModel });
  const activeLocalScheme = schemes.localSchemeViews.find((v) => v.active) || null;

  const quickViews = QUICK_HYBRID_PRESETS.map((preset) => ({ preset, info: schemes.evaluateQuickPreset(preset) }));
  const activePreset = quickViews.find(({ info }) => info.active)?.preset;
  const summary = !status || schemes.registryPending
    ? "读取中…"
    : schemes.registryReady ? activePreset?.title ?? activeLocalScheme?.title ?? "自定义" : "";

  const cards = (
    <div className="m-vm-scheme-section" id="voice-scheme-cards">
      <div className="m-vm-scheme-grid" id="voice-scheme-quick-strips">
        {quickViews.map(({ preset, info }) => {
          const Icon = preset.Icon;
          const isDownloading = schemes.quickBatch?.id === preset.id;
          const isBusy = schemes.quickBusyId === preset.id;
          const btnLabel = isDownloading
            ? "下载中…"
            : isBusy
              ? "使用中…"
              : schemes.registryPending
                ? "读取配置…"
                : info.missingSlots.length > 0
                  ? "补配置并使用"
                  : info.missingLocal.length > 0
                    ? `下载 ${formatBytes(info.missingBytes)}`
                    : "套用方案";
          return (
            <div
              key={preset.id}
              id={`voice-scheme-quick-${preset.id}`}
              className={`m-vm-scheme-card m-vm-scheme-quick${info.active ? " is-active" : ""}`}
              title={preset.summary}
            >
              <div className="m-vm-scheme-quick-head">
                <span className="m-vm-scheme-title">
                  <Icon size={14} className="m-acc" aria-hidden="true" />
                  <b>{preset.title}</b>
                </span>
              </div>
              <div className="m-vm-scheme-desc is-single">{preset.shortDesc || preset.summary}</div>
              <div className="m-vm-scheme-foot">
                {!info.active && (info.missingLocal.length > 0 || info.missingSlots.length > 0) && (
                  <details className="m-vm-scheme-missing"><summary>缺什么</summary>还缺：{[...info.missingLocal.map((m) => m.label || m.id), ...info.missingSlots.map((s) => s.missing)].join("、")}</details>
                )}
                {info.active ? (
                  <span className="m-vm-tag is-ok">{selectedSourceLabel({ idle: Boolean(voiceIdleReason(status)) })}</span>
                ) : (
                  <Button
                    variant="sec"
                    size="sm"
                    icon={info.missingLocal.length > 0 && info.missingSlots.length === 0 ? <Download size={12} aria-hidden="true" /> : null}
                    id={`voice-scheme-quick-apply-${preset.id}`}
                    disabled={Boolean(busy || schemes.quickBusyId || isDownloading || schemes.registryPending)}
                    onClick={() => void schemes.commitQuickPreset(preset, false)}
                  >
                    {btnLabel}
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </div>

      {schemes.quickGuide ? (
        <Warn tone="warn" id="voice-scheme-quick-guide">
          <div className="m-vm-inline">
            <span>
              「{schemes.quickGuide.preset.title}」还缺：{schemes.quickGuide.missingSlots.map((s) => s.missing).join("、")}。
            </span>
            <span className="m-vm-actions">
              <Button
                variant="sec"
                size="sm"
                id="voice-scheme-guide-goto"
                onClick={() => {
                  const first = schemes.quickGuide.missingSlots[0];
                  schemes.setQuickGuide(null);
                  if (first) focusBuiltinModelGroup(first.section);
                }}
              >
                原地去配置
              </Button>
              <Button
                variant="sec"
                size="sm"
                icon={<KeyRound size={12} aria-hidden="true" />}
                onClick={() => openKeyManagerDrawer({ openAdd: true })}
              >
                管理密钥
              </Button>
              {schemes.quickGuide.hasLocalPart ? (
                <LinkButton onClick={() => void schemes.commitQuickPreset(schemes.quickGuide.preset, true)}>
                  先只套用本机部分
                </LinkButton>
              ) : null}
            </span>
          </div>
        </Warn>
      ) : null}

      {schemes.quickFeedback ? (
        <Warn
          tone={schemes.quickFeedback.ok ? "info" : "warn"}
          id="voice-scheme-quick-feedback"
          data-feedback-ok={schemes.quickFeedback.ok ? "true" : "false"}
        >
          {schemes.quickFeedback.text}
        </Warn>
      ) : null}

      <details className="m-vm-details m-vm-scheme-local-fold" id="voice-scheme-local-fold">
        <summary>
          <ChevronRight size={14} className="m-vm-details-chev" aria-hidden="true" />
          <span className="m-vm-summary-title" id="voice-local-recommended">只换本机的判停、识别和合成（4 套）</span>
          {activeLocalScheme ? <span className="m-vm-tag is-ok">{activeLocalScheme.title}</span> : null}
          <span className="m-vm-muted m-vm-summary-hint">沿用当前大模型，支持一键下载与实测耗时</span>
        </summary>
        <div className="m-vm-scheme-local-grid">
          {VOICE_SCHEME_CARDS.map((scheme, idx) => {
            const view = schemes.localSchemeViews[idx];
            return (
              <div
                key={view.id}
                id={`voice-scheme-card-${view.id}`}
                className={`m-vm-scheme-card${view.active ? " is-active" : ""}`}
              >
                <div className="m-vm-scheme-top">
                  <b className="m-vm-scheme-title">{view.title}</b>
                  <div
                    className={`m-vm-scheme-measured${view.measured ? " is-measured" : ""}`}
                    id={`voice-scheme-measured-${view.id}`}
                    data-source={view.measuredSource}
                    title={view.measuredHint || undefined}
                  >
                    {view.measuredText}
                  </div>
                </div>
                <div className="m-vm-scheme-segs">
                  {view.modelSegments.map((seg) => (
                    <span className="m-vm-scheme-seg" data-scheme-seg="true" key={seg}>
                      {seg}
                    </span>
                  ))}
                </div>
                {view.sceneNote ? (
                  <div className="m-vm-scheme-desc" id={`voice-scheme-desc-${view.id}`}>
                    {view.sceneNote}
                  </div>
                ) : null}
                {view.primaryButton.state !== "loading" && view.missingModels.length > 0 && (
                  <div className="m-vm-muted" role="status" id={`voice-scheme-missing-${view.id}`}>
                    还缺：{view.missingModels.map((m) => m.label).join("、")}
                  </div>
                )}
                {view.errorText ? (
                  <div className="m-vm-bad" id={`voice-scheme-error-${view.id}`} role="alert">
                    {view.errorText}
                  </div>
                ) : null}
                {!view.errorText && view.noteText ? (
                  <div className="m-vm-muted" id={`voice-scheme-note-${view.id}`} role="status">
                    {view.noteText}
                  </div>
                ) : null}
                <div className="m-vm-actions">
                  <Button
                    variant={view.primaryButton.state === "active" ? "ghost" : "sec"}
                    size="sm"
                    id={`voice-scheme-apply-${view.id}`}
                    disabled={view.primaryButton.disabled}
                    onClick={() => void schemes.handleUse(scheme)}
                  >
                    {view.primaryButton.label}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    id={`voice-scheme-test-${view.id}`}
                    disabled={view.testButton.disabled}
                    onClick={() => void schemes.handleTest(scheme)}
                  >
                    {view.testButton.label}
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      </details>
    </div>
  );
  return <VoiceGroup id="schemes" title="换一整套方案" summary={summary} persistFold={false}>{cards}</VoiceGroup>;
}
