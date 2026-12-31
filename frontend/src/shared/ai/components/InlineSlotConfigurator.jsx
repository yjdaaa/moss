// 原地模型与密钥配置器（版本三）：
// 第一层是来源列表（选实际用哪一家），第二层自上而下是地址、密钥、模型；语音中心、创作画板与偏好设置共用。
import React, { useState } from "react";
import { ArrowLeft, Info } from "lucide-react";
import { Button, Empty, Spinner, Warn } from "../../../ui/index.js";
import { providerNeedsKey, selectedSourceLabel } from "../slotSourceState.js";
import { partitionSlotModels, resolveProviderVendorId } from "../aiProviders.js";
import { openKeyManagerDrawer } from "../aiRegistryStore.js";
import { usePhoneLayout } from "../../lib/phoneLayout.js";
import { SlotProviderList } from "./SlotProviderList.jsx";
import { VendorMark } from "./VendorMark.jsx";
import { VendorConnectFlow } from "./VendorConnectFlow.jsx";
import { ModelCapabilityEditor } from "./ModelCapabilityEditor.jsx";
import { SlotExtrasSection } from "./SlotExtrasSection.jsx";
import { SlotAnchorBar, SlotFeedbackMessages } from "./SlotAnchorBar.jsx";
import { SlotModelPicker } from "./SlotModelPicker.jsx";
import { useSlotConfigurator } from "./useSlotConfigurator.js";
import {
  LIST_VIEW,
  NO_LOCAL_SOURCES,
  addressHost,
  findBrokenSlotsForModel,
  slotServiceNoun,
} from "./slotConfigHelpers.js";
import "./aiModels.css";

export { VendorConnectFlow, ModelCapabilityEditor, findBrokenSlotsForModel };

/**
 * 单个槽位的两层模型配置：来源列表 → 某家供应商（地址、密钥、模型）。
 */
export function InlineSlotConfigurator({
  slotId,
  disabled = false,
  compact = false,
  onChanged,
  onVoiceSync,
  showTestButton = true,
  testHint = "",
  forEdit = false,
  onOpenKeyManager,
  onDraftChange,
  localSources = NO_LOCAL_SOURCES,
  runtimeOverride = null,
  onSwitchToCloud,
  idleReason = "",
  runtimeBinding = null,
  runtimeSync = null,
  switchEpoch = "",
  externalBusy = false,
  onBusyChange,
  boundProviderContent = null,
  initialView = LIST_VIEW,
}) {
  const phoneLayout = usePhoneLayout();
  const [connectFormOpen, setConnectFormOpen] = useState(false);
  const cfg = useSlotConfigurator({
    slotId,
    disabled,
    onChanged,
    onVoiceSync,
    showTestButton,
    forEdit,
    onDraftChange,
    localSources,
    runtimeOverride,
    onSwitchToCloud,
    idleReason,
    runtimeBinding,
    runtimeSync,
    switchEpoch,
    externalBusy,
    onBusyChange,
    initialView,
  });

  const localStateLabel = (source) => (
    source.active ? selectedSourceLabel({ problem: source.problem, idle: Boolean(idleReason) }) : ""
  );

  const sourceRows = [
    ...localSources.map((source) => ({
      key: `local:${source.id}`,
      Icon: source.Icon,
      name: source.name,
      sub: source.sub,
      warn: source.warn,
      checked: source.active,
      stateText: localStateLabel(source),
      useDisabled: Boolean(source.disabledReason),
      useTitle: source.disabledReason || (source.active ? "已选这一家，要换请打开另一行" : `改用${source.name}`),
    })),
    ...cfg.slotProviders.map((provider) => {
      const bound = cfg.boundProvider?.id === provider.id;
      const checked = bound && cfg.boundState.selected;
      const last = cfg.lastModels.get(provider.id);
      const problem = bound
        ? (cfg.scopeStale ? "地址改过" : "")
        : !provider.enabled
          ? "已停用"
          : providerNeedsKey(provider)
            ? "未填密钥"
            : "";
      return {
        key: provider.id,
        vendorId: resolveProviderVendorId(provider, cfg.effectiveCatalog),
        name: provider.name,
        tag: provider.protocol === "local_gateway" ? "本机网关" : "",
        sub: [
          problem,
          addressHost(provider.base_url),
          `${partitionSlotModels(slotId, provider).matched.length} 个可用模型`,
          last ? `${bound ? "当前" : "上次用"} ${last.model_id}` : "",
          bound && cfg.currentBinding.fallback ? `备用 ${cfg.currentBinding.fallback.model_id}` : "",
        ].filter(Boolean).join(" · "),
        warn: Boolean(problem) || (bound && cfg.boundState.problem),
        keyHint: provider.has_key ? provider.key_hint || "已存密钥" : "",
        checked,
        stateText: bound ? cfg.boundState.label : "",
        boundState: bound ? cfg.boundState.label : undefined,
        useDisabled: cfg.cloudLocked,
        useTitle: cfg.cloudLocked
          ? runtimeOverride.lockedReason
          : checked
            ? "已选这一家，要换请打开另一行"
            : [last ? `改用 ${last.model_id}` : "先选一个模型", cfg.canSwitchToCloud ? runtimeOverride.impact : ""].filter(Boolean).join("；"),
      };
    }),
  ];

  const renderBackHeader = (title, mark, actions = null) => (
    <div className="m-ai-src-head">
      <Button
        variant="ghost"
        size="sm"
        icon={<ArrowLeft size={13} aria-hidden="true" />}
        data-source-back="true"
        onClick={() => {
          cfg.setView(LIST_VIEW);
          cfg.setErrorMsg("");
        }}
      >
        返回
      </Button>
      {mark}
      <strong>{title}</strong>
      {actions ? <span className="m-ai-src-head-actions">{actions}</span> : null}
    </div>
  );

  const renderUnsupportedProvidersHint = () => {
    if (cfg.unsupportedSavedProviders.length === 0) return null;
    const keyed = cfg.unsupportedSavedProviders.filter((p) => p.has_key);
    const keyless = cfg.unsupportedSavedProviders.filter((p) => !p.has_key);
    const noun = slotServiceNoun(slotId);
    let text = "";
    if (keyed.length > 0 && keyless.length === 0) {
      text = `${keyed.map((p) => p.name).join("、")} 已存密钥，但 MOSS 的${noun}接不了它们的接口`;
    } else if (keyed.length === 0 && keyless.length > 0) {
      text = `${keyless.map((p) => p.name).join("、")} 已接入，但 MOSS 的${noun}接不了它们的接口`;
    } else {
      text = `${keyed.map((p) => p.name).join("、")} 已存密钥、${keyless.map((p) => p.name).join("、")} 已接入，但 MOSS 的${noun}接不了它们的接口`;
    }
    return (
      <p className="m-ai-unsupported-hint" data-unsupported-providers-hint="true">
        <Info size={13} aria-hidden="true" />
        <span>{text}</span>
      </p>
    );
  };

  const hasActivePendingDraft = Boolean(cfg.pendingSelection && cfg.pendingProvider);
  const showAnchorBar = Boolean(cfg.activeProvider || hasActivePendingDraft);

  const feedbackProps = {
    errorMsg: cfg.errorMsg,
    switchResult: cfg.switchResult,
    switchEpoch,
    cloudLocked: cfg.cloudLocked,
    currentBinding: cfg.currentBinding,
    boundLive: cfg.boundLive,
    idleReason,
    isReadonly: cfg.isReadonly,
    controlsBusy: cfg.controlsBusy,
    onRetrySwitch: cfg.retrySwitch,
    statusMsg: cfg.statusMsg,
    lastUndoBinding: cfg.lastUndoBinding,
    onUndoLastSwitch: cfg.handleUndoLastSwitch,
    voiceSync: cfg.voiceSync,
    voiceSyncTimedOut: cfg.voiceSyncTimedOut,
    onRetryVoiceSyncPoll: cfg.retryVoiceSyncPoll,
  };

  return (
    <div
      ref={cfg.rootRef}
      tabIndex={-1}
      className={`m-ai-cfg${compact ? " is-compact" : ""}${cfg.isReadonly ? " is-readonly" : ""}`}
      data-slot-configurator={slotId}
      data-slot-dirty={cfg.draftPayload.dirty ? "true" : "false"}
      data-source-screen={cfg.screen}
    >
      {cfg.isReadonly ? (
        <Warn tone="info" role="note">模型与密钥仅支持在电脑端主窗口修改。</Warn>
      ) : null}

      {cfg.loading && !cfg.snapshot ? (
        <Spinner size="sm" inline label="正在加载可用服务商与模型…" />
      ) : null}

      {cfg.storeError && !cfg.forbidden ? (
        <p className="m-ai-note is-warn" role="alert">{cfg.storeError}</p>
      ) : null}

      {cfg.screen === "list" ? (
        <>
          {cfg.isRuntimeOverride && !localSources.some((source) => source.active) ? (
            <p className="m-ai-note" data-runtime-note="true">
              {[runtimeOverride.text, cfg.cloudLocked ? runtimeOverride.lockedReason : ""].filter(Boolean).join(" · ")}
            </p>
          ) : null}
          {cfg.hasSources ? (
            <SlotProviderList
              label={cfg.slotDef?.label || slotId}
              rows={sourceRows}
              disabled={cfg.isReadonly || cfg.controlsBusy}
              onUse={(key) => void cfg.handleUseSource(key)}
              onOpen={cfg.openSource}
              onAdd={cfg.isReadonly ? undefined : () => cfg.setView({ kind: "add" })}
              onManageKeys={cfg.isReadonly ? undefined : (onOpenKeyManager || openKeyManagerDrawer)}
            />
          ) : null}
        </>
      ) : null}

      {cfg.screen === "list" || cfg.screen === "add" ? renderUnsupportedProvidersHint() : null}

      {cfg.screen === "local" ? (
        <>
          {renderBackHeader(cfg.openLocalSource.name, <VendorMark Icon={cfg.openLocalSource.Icon} />)}
          {cfg.openLocalSource.renderDetail({
            openAdd: () => cfg.setView({ kind: "add" }),
            applySource: cfg.applyLocalSource,
            busy: cfg.isReadonly || cfg.controlsBusy,
            stateLabel: localStateLabel(cfg.openLocalSource),
          })}
        </>
      ) : null}

      {cfg.screen === "add" ? (
        <>
          {cfg.hasSources && !(phoneLayout && connectFormOpen) ? renderBackHeader("添加服务商", null) : null}
          <VendorConnectFlow
            slotId={slotId}
            catalog={cfg.effectiveCatalog}
            snapshot={cfg.snapshot}
            providers={cfg.providers}
            disabled={cfg.isReadonly}
            busy={Boolean(cfg.busyTag)}
            showFooterLink={!cfg.hasSources}
            onFormActiveChange={setConnectFormOpen}
            onOpenKeyManager={onOpenKeyManager}
            onSelectExisting={(prov) => cfg.openSource(prov.id)}
            onCreatedProvider={async (created, createRes, refreshRes, note) => {
              await cfg.notifyAfterMutation(refreshRes?.ok ? refreshRes : createRes);
              if (created?.id) cfg.openSource(created.id);
              cfg.setStatusMsg(note || "已接入新服务商");
            }}
          />
        </>
      ) : null}

      {!showAnchorBar ? <SlotFeedbackMessages {...feedbackProps} errorText={cfg.errorMsg} /> : null}

      {cfg.effectiveForEdit && !cfg.activeProvider ? (
        <Empty
          title="请先选定生图服务商与模型"
          detail="参考改图与生图共用同一家服务商与密钥。"
        />
      ) : null}

      {cfg.activeProvider ? (
        <SlotModelPicker
          slotId={slotId}
          effectiveForEdit={cfg.effectiveForEdit}
          activeProvider={cfg.activeProvider}
          boundProvider={cfg.boundProvider}
          currentBinding={cfg.currentBinding}
          isBound={cfg.isBound}
          snapshot={cfg.snapshot}
          effectiveCatalog={cfg.effectiveCatalog}
          isReadonly={cfg.isReadonly}
          busyTag={cfg.busyTag}
          controlsBusy={cfg.controlsBusy}
          activeUsedSlots={cfg.activeUsedSlots}
          flashKeyProviderId={cfg.flashKeyProviderId}
          requiredCap={cfg.requiredCap}
          requiredCapLabel={cfg.requiredCapLabel}
          boundState={cfg.boundState}
          boundLive={cfg.boundLive}
          pendingSelection={cfg.pendingSelection}
          modelQuery={cfg.modelQuery}
          setModelQuery={cfg.setModelQuery}
          showFamilyToggle={cfg.showFamilyToggle}
          showAllFamilies={cfg.showAllFamilies}
          setShowAllFamilies={cfg.setShowAllFamilies}
          partition={cfg.partition}
          displayedMatched={cfg.displayedMatched}
          collapsedOldCount={cfg.collapsedOldCount}
          matchedMakerGroups={cfg.matchedMakerGroups}
          useCompactPills={cfg.useCompactPills}
          queryExistsExact={cfg.queryExistsExact}
          pinnedMismatchBoundModel={cfg.pinnedMismatchBoundModel}
          unknownOpen={cfg.unknownOpen}
          setUnknownOpen={cfg.setUnknownOpen}
          hiddenOpen={cfg.hiddenOpen}
          setHiddenOpen={cfg.setHiddenOpen}
          editingCapModelId={cfg.editingCapModelId}
          setEditingCapModelId={cfg.setEditingCapModelId}
          activeGroupSummary={cfg.activeGroupSummary}
          pendingGroupSummary={cfg.pendingGroupSummary}
          anchorModelIdsForGroups={cfg.anchorModelIdsForGroups}
          revealAnchorNonce={cfg.revealAnchorNonce}
          revealModelIdsForGroups={cfg.revealModelIdsForGroups}
          makerManualByProvider={cfg.makerManualByProvider}
          setMakerManualByProvider={cfg.setMakerManualByProvider}
          renderBackHeader={renderBackHeader}
          onUnbindSlot={cfg.handleUnbindSlot}
          onDeleteProvider={cfg.handleDeleteProvider}
          onSaveAddress={cfg.handleSaveAddress}
          onReplaceKey={cfg.handleReplaceKey}
          onEnableProvider={cfg.handleEnableProvider}
          onClearKey={cfg.handleClearKey}
          onRefreshModels={cfg.handleRefreshModels}
          onStageModel={cfg.handleStageModel}
          onQuickMarkCapable={cfg.handleQuickMarkCapable}
          onUpdateModelCaps={cfg.handleUpdateModelCaps}
          onAddAndStageManualModel={cfg.handleAddAndStageManualModel}
        />
      ) : null}

      <SlotExtrasSection
        slotId={slotId}
        screen={cfg.screen}
        effectiveForEdit={cfg.effectiveForEdit}
        isBound={cfg.isBound}
        boundProvider={cfg.boundProvider}
        activeProvider={cfg.activeProvider}
        currentBinding={cfg.currentBinding}
        providers={cfg.providers}
        effectiveCatalog={cfg.effectiveCatalog}
        pendingSelection={cfg.pendingSelection}
        pendingProvider={cfg.pendingProvider}
        isReadonly={cfg.isReadonly}
        busyTag={cfg.busyTag}
        controlsBusy={cfg.controlsBusy}
        editModelInput={cfg.editModelInput}
        setEditModelInput={cfg.setEditModelInput}
        onSaveDrawEditModel={cfg.handleSaveDrawEditModel}
        onSaveDrawImageDialect={cfg.handleSaveDrawImageDialect}
        ttsVoiceDraft={cfg.ttsVoiceDraft}
        setTtsVoiceDraft={cfg.setTtsVoiceDraft}
        ttsSpeedDraft={cfg.ttsSpeedDraft}
        setTtsSpeedDraft={cfg.setTtsSpeedDraft}
        ttsPromptDraft={cfg.ttsPromptDraft}
        setTtsPromptDraft={cfg.setTtsPromptDraft}
        ttsExtrasDirty={cfg.ttsExtrasDirty}
        setTtsExtrasDirty={cfg.setTtsExtrasDirty}
        onSaveVoiceTtsExtras={cfg.handleSaveVoiceTtsExtras}
        onSelectFallback={cfg.handleSelectFallback}
      />

      {boundProviderContent && cfg.activeProvider?.id === cfg.boundProvider?.id ? boundProviderContent : null}

      {showAnchorBar ? (
        <SlotAnchorBar
          anchorBarRef={cfg.anchorBarRef}
          slotId={slotId}
          effectiveForEdit={cfg.effectiveForEdit}
          isReadonly={cfg.isReadonly}
          isBound={cfg.isBound}
          boundProvider={cfg.boundProvider}
          currentBinding={cfg.currentBinding}
          pendingSelection={cfg.pendingSelection}
          pendingProvider={cfg.pendingProvider}
          pendingProblem={cfg.pendingProblem}
          pendingPlan={cfg.pendingPlan}
          savedProblem={cfg.savedProblem}
          rescopePlan={cfg.rescopePlan}
          boundState={cfg.boundState}
          boundLive={cfg.boundLive}
          isRuntimeOverride={cfg.isRuntimeOverride}
          runtimeOverride={runtimeOverride}
          canSwitchToCloud={cfg.canSwitchToCloud}
          cloudLocked={cfg.cloudLocked}
          scopeStale={cfg.scopeStale}
          idleReason={idleReason}
          busyTag={cfg.busyTag}
          controlsBusy={cfg.controlsBusy}
          showTestButton={showTestButton}
          testHint={testHint}
          testTarget={cfg.testState.testTarget}
          testTargetKey={cfg.testState.testTargetKey}
          testingTargetKey={cfg.testState.testingTargetKey}
          testResult={cfg.testState.testResult}
          testAbortRef={cfg.testState.testAbortRef}
          previewPlaying={cfg.testState.previewPlaying}
          previewHint={cfg.testState.previewHint}
          onStartPreview={cfg.testState.startPreview}
          onStopPreview={cfg.testState.stopPreview}
          onTestTarget={cfg.testState.handleTestTarget}
          onStopTest={cfg.testState.stopSlotTest}
          onConfirmPending={cfg.handleConfirmPending}
          onUseSaved={cfg.handleUseSaved}
          onCancelPending={() => {
            cfg.setPendingSelection(null);
            cfg.setErrorMsg("");
          }}
          feedbackProps={feedbackProps}
        />
      ) : null}
    </div>
  );
}
