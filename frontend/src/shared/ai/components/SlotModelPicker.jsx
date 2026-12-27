import React from "react";
import {
  Check,
  ChevronRight,
  Layers,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Trash2,
  Wrench,
} from "lucide-react";
import { Button, Empty, Field, LinkButton, Segmented } from "../../../ui/index.js";
import {
  AI_CAPABILITY_KEYS,
  compactModelCapTags,
  effectiveModelCapabilities,
  formatContextWindow,
  isDedicatedAudioProtocolModel,
  modelFullCapSummary,
  modelShortDisplayName,
  protocolUsesStaticModelPresets,
  resolveProviderVendorId,
  slotDisplayName,
  slotModelMatch,
} from "../aiProviders.js";
import { InlineKeyReplaceRow } from "./InlineKeyReplaceRow.jsx";
import { ModelCapabilityEditor } from "./ModelCapabilityEditor.jsx";
import { ModelMakerGroups } from "./ModelMakerGroups.jsx";
import { ProviderAddressRow } from "./ProviderAddressRow.jsx";
import { VendorMark } from "./VendorMark.jsx";
import {
  buildCapabilityBadges,
  findBrokenSlotsForModel,
  slotCapListLabel,
} from "./slotConfigHelpers.js";
import "./aiModels.css";

const FAMILY_OPTIONS = Object.freeze([
  { value: "latest", label: "每系最新" },
  { value: "all", label: "全部" },
]);

/** 第二层：单个供应商详情（返回、地址、密钥、搜索/版本切换/刷新、模型分组与折叠区）。 */
export function SlotModelPicker({
  slotId,
  effectiveForEdit,
  activeProvider,
  boundProvider,
  currentBinding,
  isBound,
  snapshot,
  effectiveCatalog,
  isReadonly,
  busyTag,
  controlsBusy,
  activeUsedSlots,
  flashKeyProviderId,
  requiredCap,
  requiredCapLabel,
  boundState,
  boundLive,
  pendingSelection,
  modelQuery,
  setModelQuery,
  showFamilyToggle,
  showAllFamilies,
  setShowAllFamilies,
  partition,
  displayedMatched,
  collapsedOldCount,
  matchedMakerGroups,
  useCompactPills,
  queryExistsExact,
  pinnedMismatchBoundModel,
  unknownOpen,
  setUnknownOpen,
  hiddenOpen,
  setHiddenOpen,
  editingCapModelId,
  setEditingCapModelId,
  activeGroupSummary,
  pendingGroupSummary,
  anchorModelIdsForGroups,
  revealAnchorNonce,
  revealModelIdsForGroups,
  makerManualByProvider,
  setMakerManualByProvider,
  renderBackHeader,
  onUnbindSlot,
  onDeleteProvider,
  onSaveAddress,
  onReplaceKey,
  onEnableProvider,
  onClearKey,
  onRefreshModels,
  onStageModel,
  onQuickMarkCapable,
  onUpdateModelCaps,
  onAddAndStageManualModel,
}) {
  const totalModelsOnProvider = Array.isArray(activeProvider?.models) ? activeProvider.models.length : 0;
  const trimmedModelQuery = modelQuery.trim();
  const effectiveUnknownOpen = Boolean(unknownOpen || trimmedModelQuery);

  const renderModelRow = (provider, model, { mode = "matched", isMismatchPinned = false } = {}) => {
    const isActiveBound = Boolean(
      isBound
        && currentBinding.provider_id === provider.id
        && (effectiveForEdit
          ? currentBinding.extras?.edit_model_id === model.id
          : currentBinding.model_id === model.id),
    );
    const isPending = Boolean(
      pendingSelection
        && pendingSelection.providerId === provider.id
        && Boolean(pendingSelection.forEdit) === effectiveForEdit
        && pendingSelection.modelId === model.id,
    );
    const verdict = slotModelMatch(slotId, model, { forEdit: effectiveForEdit });
    const isDedicatedAudio = (slotId === "voice_asr" || slotId === "voice_tts")
      && isDedicatedAudioProtocolModel(model.id);
    const canPick = !isReadonly && provider.enabled && verdict === "match";
    const capOpen = editingCapModelId === model.id;
    const badges = buildCapabilityBadges(model, requiredCap);
    const ctxLabel = formatContextWindow(model.context_window);
    const brokenSlots = capOpen ? findBrokenSlotsForModel(snapshot, provider.id, model) : [];
    const modelState = isPending
      ? "pending"
      : isActiveBound
        ? (boundLive ? "active" : "cloud-selected")
        : "idle";

    return (
      <div
        key={model.id}
        className={`m-ai-model-row${isActiveBound ? " is-active" : ""}${isActiveBound && !boundLive ? " is-override" : ""}${isPending ? " is-pending" : ""}${isMismatchPinned ? " is-mismatch" : ""}`}
        data-model-id={model.id}
        data-model-state={modelState}
        data-bound-state={isActiveBound ? boundState.label : undefined}
      >
        <div className="m-ai-model-main">
          <button
            type="button"
            className="m-ai-model-pick"
            data-model-pick="true"
            role="radio"
            aria-checked={isPending || (!pendingSelection && isActiveBound)}
            disabled={!canPick || Boolean(busyTag)}
            onClick={() => onStageModel(provider, model.id)}
          >
            <span className="m-ai-radio" aria-hidden="true">
              <Check size={11} strokeWidth={3} />
            </span>
            <span className="m-ai-model-tx">
              <span className="m-ai-model-id m-mono">{model.id}</span>
              {model.display_name && model.display_name !== model.id ? (
                <small className="m-ai-model-sub">{model.display_name}</small>
              ) : null}
            </span>
            <span className="m-ai-cap-badges">
              {ctxLabel ? <span className="m-ai-cap-tag m-mono">{ctxLabel}</span> : null}
              {badges.map((b) => (
                <span key={b.key} className={`m-ai-cap-tag${b.hit ? " is-hit" : ""}`}>
                  {b.label}
                </span>
              ))}
            </span>
          </button>

          {isDedicatedAudio ? (
            <span className="m-ai-tag" data-dedicated-protocol-tag="true">
              需要专用接口
            </span>
          ) : null}

          {isPending ? (
            <span className="m-ai-tag is-acc">待确认</span>
          ) : isActiveBound ? (
            verdict === "match" ? (
              <span
                className={`m-ai-tag ${boundLive ? "is-ok" : "is-warn"}`}
                data-inuse-badge={boundLive ? "true" : undefined}
              >
                {boundState.label}
              </span>
            ) : (
              <span className="m-ai-tag is-warn">能力不符</span>
            )
          ) : null}

          {mode === "unknown" && !isReadonly && requiredCap && requiredCap !== "jev" && !isDedicatedAudio ? (
            <Button
              variant="sec"
              size="sm"
              disabled={Boolean(busyTag)}
              onClick={() => onQuickMarkCapable(provider, model)}
            >
              标为能做{requiredCapLabel}
            </Button>
          ) : null}

          {!isReadonly ? (
            <Button
              variant="ghost"
              size="sm"
              icon={<SlidersHorizontal size={12} aria-hidden="true" />}
              aria-expanded={capOpen}
              disabled={Boolean(busyTag)}
              onClick={() => setEditingCapModelId(capOpen ? "" : model.id)}
            >
              {capOpen ? "完成" : "改能力"}
            </Button>
          ) : null}
        </div>

        {capOpen ? (
          <ModelCapabilityEditor
            model={model}
            requiredCap={requiredCap}
            affectedBrokenSlots={brokenSlots}
            disabled={isReadonly}
            busy={Boolean(busyTag)}
            onToggleCap={(cap) => {
              const nextSet = new Set(effectiveModelCapabilities(model));
              if (nextSet.has(cap)) nextSet.delete(cap);
              else nextSet.add(cap);
              const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
              void onUpdateModelCaps(provider, model, nextOverrides, "");
            }}
            onResetOverrides={() => {
              void onUpdateModelCaps(provider, model, null, `已恢复 ${model.id} 自动识别能力`);
            }}
          />
        ) : null}
      </div>
    );
  };

  const renderCompactPill = (provider, model, duplicateNames) => {
    const isActiveBound = Boolean(
      isBound
        && currentBinding.provider_id === provider.id
        && (effectiveForEdit
          ? currentBinding.extras?.edit_model_id === model.id
          : currentBinding.model_id === model.id),
    );
    const isPending = Boolean(
      pendingSelection
        && pendingSelection.providerId === provider.id
        && Boolean(pendingSelection.forEdit) === effectiveForEdit
        && pendingSelection.modelId === model.id,
    );
    const verdict = slotModelMatch(slotId, model, { forEdit: effectiveForEdit });
    const canPick = !isReadonly && provider.enabled && verdict === "match";
    const capOpen = editingCapModelId === model.id;
    const shortName = modelShortDisplayName(model);
    const isDuplicate = duplicateNames.has(shortName.toLowerCase());
    const ctxLabel = formatContextWindow(model.context_window);
    const capTags = compactModelCapTags(model, { slotId, forEdit: effectiveForEdit, inDrawer: false });
    const fullTitle = modelFullCapSummary(model);
    const modelState = isPending
      ? "pending"
      : isActiveBound
        ? (boundLive ? "active" : "cloud-selected")
        : "idle";

    return (
      <div
        key={model.id}
        className={`m-ai-mpill${isActiveBound ? " is-active" : ""}${isActiveBound && !boundLive ? " is-override" : ""}${isPending ? " is-pending" : ""}`}
        data-model-id={model.id}
        data-model-state={modelState}
        data-bound-state={isActiveBound ? boundState.label : undefined}
        data-compact-pill="true"
      >
        <button
          type="button"
          className="m-ai-mpill-pick"
          data-model-pick="true"
          role="radio"
          aria-checked={isPending || (!pendingSelection && isActiveBound)}
          title={fullTitle}
          aria-label={fullTitle}
          disabled={!canPick || Boolean(busyTag)}
          onClick={() => onStageModel(provider, model.id)}
        >
          {isPending ? (
            <span className="m-ai-mpill-check is-pending" aria-hidden="true">
              <Check size={10} strokeWidth={3.2} />
            </span>
          ) : isActiveBound ? (
            <span className={`m-ai-mpill-check${boundLive ? "" : " is-override"}`} aria-hidden="true">
              <Check size={10} strokeWidth={3.2} />
            </span>
          ) : null}
          <span className="m-ai-mpill-name">{shortName}</span>
          {capTags.length > 0 ? (
            <span className="m-ai-mpill-caps" data-compact-caps={capTags.join(",")}>
              {capTags.join(" · ")}
            </span>
          ) : null}
          {isDuplicate && model.id !== shortName ? (
            <span className="m-ai-mpill-disambig m-mono" data-disambig-id={model.id}>
              {model.id}
            </span>
          ) : null}
          {ctxLabel ? <span className="m-ai-mpill-ctx m-mono">{ctxLabel}</span> : null}
        </button>
        {!isReadonly ? (
          <button
            type="button"
            className={`m-ai-mpill-cap-btn${capOpen ? " is-open" : ""}`}
            data-cap-btn="true"
            aria-expanded={capOpen}
            aria-label={`修改 ${model.id} 能力`}
            title={capOpen ? "收起能力编辑" : "修改能力"}
            disabled={Boolean(busyTag)}
            onClick={() => setEditingCapModelId(capOpen ? "" : model.id)}
          >
            <SlidersHorizontal size={11} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    );
  };

  return (
    <>
      {effectiveForEdit
        ? null
        : renderBackHeader(
          activeProvider.name,
          <VendorMark vendorId={resolveProviderVendorId(activeProvider, effectiveCatalog)} />,
          isReadonly ? null : (
            <>
              {boundProvider?.id === activeProvider.id ? (
                <Button
                  variant="ghost"
                  size="sm"
                  data-unbind-slot-btn="true"
                  disabled={controlsBusy}
                  title={`「${slotDisplayName(slotId)}」不再用这一家，密钥保留`}
                  onClick={() => void onUnbindSlot()}
                >
                  暂不使用
                </Button>
              ) : null}
              <Button
                variant="ghost"
                size="sm"
                icon={<Trash2 size={13} aria-hidden="true" />}
                data-delete-provider-btn="true"
                disabled={controlsBusy}
                onClick={() => void onDeleteProvider(activeProvider)}
              >
                删除
              </Button>
            </>
          ),
        )}

      <div className="m-ai-conn">
        <ProviderAddressRow
          key={activeProvider.id}
          provider={activeProvider}
          vendorId={resolveProviderVendorId(activeProvider, effectiveCatalog)}
          catalog={effectiveCatalog}
          disabled={isReadonly}
          busy={Boolean(busyTag)}
          onSave={(change) => onSaveAddress(activeProvider, change)}
        />
        <InlineKeyReplaceRow
          provider={activeProvider}
          usedSlots={activeUsedSlots}
          currentSlotId={slotId}
          catalog={effectiveCatalog}
          disabled={isReadonly}
          busy={Boolean(busyTag)}
          flashDone={flashKeyProviderId === activeProvider.id}
          onReplaceKey={onReplaceKey}
          onEnableProvider={onEnableProvider}
          onClearKey={onClearKey}
        />
      </div>

      <div className="m-ai-tools">
        <Field
          type="search"
          autoComplete="off"
          aria-label="搜索模型"
          placeholder="搜模型，或输入完整模型 ID 添加"
          value={modelQuery}
          onChange={setModelQuery}
        />
        {showFamilyToggle ? (
          <Segmented
            size="sm"
            label="模型版本筛选"
            value={showAllFamilies ? "all" : "latest"}
            onChange={(val) => setShowAllFamilies(val === "all")}
            options={FAMILY_OPTIONS}
          />
        ) : null}
        {!isReadonly ? (
          <Button
            variant="ghost"
            size="sm"
            busy={busyTag === `refresh-${activeProvider.id}`}
            icon={<RefreshCw size={13} aria-hidden="true" />}
            disabled={Boolean(busyTag)}
            title={protocolUsesStaticModelPresets(activeProvider.protocol)
              ? "读取内置预设模型，不发网络请求"
              : "仅发 1 次免费只读请求获取模型列表"}
            onClick={() => void onRefreshModels(activeProvider)}
          >
            {protocolUsesStaticModelPresets(activeProvider.protocol) ? "载入预设" : "刷新列表"}
          </Button>
        ) : null}
      </div>

      {pinnedMismatchBoundModel ? (
        <div className="m-ai-pinned-warn" data-pinned-mismatch="true">
          <p className="m-ai-note is-warn" role="status">
            已绑定的 <span className="m-mono">{pinnedMismatchBoundModel.model.id}</span>{" "}
            {(slotId === "voice_asr" || slotId === "voice_tts") && isDedicatedAudioProtocolModel(pinnedMismatchBoundModel.model.id)
              ? "需要专用接口，当前槽位不支持"
              : pinnedMismatchBoundModel.verdict === "unknown"
                ? "尚未标注能力"
                : `未标「${requiredCapLabel}」能力`}
            ，已保留绑定不会自动解绑；可点「改能力」补标，或改选下方模型。
          </p>
          {renderModelRow(activeProvider, pinnedMismatchBoundModel.model, {
            mode: pinnedMismatchBoundModel.verdict === "unknown" ? "unknown" : "matched",
            isMismatchPinned: true,
          })}
        </div>
      ) : null}

      <div
        className="m-ai-model-list"
        data-model-list="true"
        role="radiogroup"
        aria-label="可用模型列表"
      >
        {effectiveForEdit && isBound ? (() => {
          const isFollowGenActive = !currentBinding.extras?.edit_model_id;
          const isFollowGenPending = Boolean(pendingSelection?.forEdit && pendingSelection.modelId === "");
          return (
            <div
              className={`m-ai-model-row${isFollowGenActive ? " is-active" : ""}${isFollowGenActive && !boundLive ? " is-override" : ""}${isFollowGenPending ? " is-pending" : ""}`}
              data-model-id=""
              data-bound-state={isFollowGenActive ? boundState.label : undefined}
            >
              <div className="m-ai-model-main">
                <button
                  type="button"
                  className="m-ai-model-pick"
                  data-model-pick="true"
                  role="radio"
                  aria-checked={isFollowGenPending || (!pendingSelection && isFollowGenActive)}
                  disabled={isReadonly || Boolean(busyTag)}
                  onClick={() => onStageModel(boundProvider, "")}
                >
                  <span className="m-ai-radio" aria-hidden="true">
                    <Check size={11} strokeWidth={3} />
                  </span>
                  <span className="m-ai-model-tx">
                    <span className="m-ai-model-id">跟生图用同一个模型</span>
                    <small className="m-ai-model-sub m-mono">{currentBinding.model_id}</small>
                  </span>
                </button>
                {isFollowGenPending ? (
                  <span className="m-ai-tag is-acc">待确认</span>
                ) : isFollowGenActive ? (
                  <span className={`m-ai-tag ${boundLive ? "is-ok" : "is-warn"}`} data-inuse-badge={boundLive ? "true" : undefined}>
                    {boundState.label}
                  </span>
                ) : null}
              </div>
            </div>
          );
        })() : null}

        <ModelMakerGroups
          providerId={activeProvider.id}
          groups={matchedMakerGroups}
          summary={`${slotCapListLabel(slotId, requiredCapLabel)} · ${displayedMatched.length} 个${collapsedOldCount > 0 ? ` · 另有 ${collapsedOldCount} 个旧款` : ""}`}
          totalCount={displayedMatched.length}
          useCompactPills={useCompactPills}
          hasSearchQuery={Boolean(trimmedModelQuery)}
          anchorModelIds={anchorModelIdsForGroups}
          activeSummary={activeGroupSummary}
          pendingSummary={pendingGroupSummary}
          groupDataAttr="data-maker-group"
          editingModelId={isReadonly ? "" : editingCapModelId}
          revealNonce={revealAnchorNonce}
          revealModelIds={revealModelIdsForGroups}
          manualByProvider={makerManualByProvider}
          onManualByProviderChange={setMakerManualByProvider}
          renderModel={(model, group) => (
            useCompactPills
              ? renderCompactPill(activeProvider, model, group.duplicateNames)
              : renderModelRow(activeProvider, model, { mode: "matched" })
          )}
          renderGroupCapEditor={(editingModel) => {
            const brokenSlots = findBrokenSlotsForModel(snapshot, activeProvider.id, editingModel);
            return (
              <div className="m-ai-maker-cap-panel" data-editing-model-id={editingModel.id}>
                <div className="m-ai-maker-cap-head">
                  <span className="m-mono">{editingModel.id}</span>
                  <LinkButton onClick={() => setEditingCapModelId("")}>完成</LinkButton>
                </div>
                <ModelCapabilityEditor
                  model={editingModel}
                  requiredCap={requiredCap}
                  affectedBrokenSlots={brokenSlots}
                  disabled={isReadonly}
                  busy={Boolean(busyTag)}
                  onToggleCap={(cap) => {
                    const nextSet = new Set(effectiveModelCapabilities(editingModel));
                    if (nextSet.has(cap)) nextSet.delete(cap);
                    else nextSet.add(cap);
                    const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                    void onUpdateModelCaps(activeProvider, editingModel, nextOverrides, "");
                  }}
                  onResetOverrides={() => {
                    void onUpdateModelCaps(activeProvider, editingModel, null, `已恢复 ${editingModel.id} 自动识别能力`);
                  }}
                />
              </div>
            );
          }}
        />

        {partition.matched.length === 0 && !pinnedMismatchBoundModel ? (
          <Empty
            title={
              trimmedModelQuery
                ? `没有匹配「${trimmedModelQuery}」的${requiredCapLabel}模型`
                : totalModelsOnProvider === 0
                  ? "还没有拉取模型目录"
                  : `当前服务商下暂无标为能做「${requiredCapLabel}」的模型`
            }
            detail={
              trimmedModelQuery
                ? "可直接点击下方添加该模型 ID，或在下方折叠区检查未标注模型。"
                : "可点上方「刷新列表」、展开下方未标注模型补标能力，或在搜索框输入模型 ID 添加。"
            }
          />
        ) : null}

        {partition.unknown.length > 0 ? (
          <div className="m-ai-fold-block">
            <button
              type="button"
              data-fold-section="unknown"
              className={`m-ai-fold-btn${effectiveUnknownOpen ? " is-open" : ""}`}
              aria-expanded={effectiveUnknownOpen}
              onClick={() => setUnknownOpen((prev) => !prev)}
            >
              <Layers size={14} className="m-ai-ico-muted" aria-hidden="true" />
              <span>还有 {partition.unknown.length} 个没标能力</span>
              <span className="m-ai-fold-hint">
                {effectiveUnknownOpen ? "收起" : `确认可用可一键标为能做${requiredCapLabel}`}
              </span>
              <ChevronRight size={14} className="m-ai-fold-chev" aria-hidden="true" />
            </button>
            {effectiveUnknownOpen ? (
              <div className="m-ai-fold-list">
                {partition.unknown.map((model) => renderModelRow(activeProvider, model, { mode: "unknown" }))}
              </div>
            ) : null}
          </div>
        ) : null}

        {partition.hidden.length > 0 ? (
          <div className="m-ai-fold-block">
            <button
              type="button"
              data-fold-section="hidden"
              className={`m-ai-fold-btn is-muted${hiddenOpen ? " is-open" : ""}`}
              aria-expanded={hiddenOpen}
              onClick={() => setHiddenOpen((prev) => !prev)}
            >
              <Wrench size={14} className="m-ai-ico-muted" aria-hidden="true" />
              <span>
                {requiredCap === "jev"
                  ? `已隐藏 ${partition.hidden.length} 个其他对话 / 非 Jev 模型`
                  : `已隐藏 ${partition.hidden.length} 个不能${requiredCapLabel}的`}
              </span>
              <span className="m-ai-fold-hint">{hiddenOpen ? "收起" : "展开核对"}</span>
              <ChevronRight size={14} className="m-ai-fold-chev" aria-hidden="true" />
            </button>
            {hiddenOpen ? (
              <div className="m-ai-fold-list">
                {partition.hidden.map((model) => renderModelRow(activeProvider, model, { mode: "hidden" }))}
              </div>
            ) : null}
          </div>
        ) : null}

        {!isReadonly && trimmedModelQuery && !queryExistsExact ? (
          <Button
            variant="sec"
            size="sm"
            icon={<Plus size={14} aria-hidden="true" />}
            disabled={Boolean(busyTag)}
            onClick={() => void onAddAndStageManualModel(activeProvider, trimmedModelQuery)}
          >
            手动添加并选中 <span className="m-mono">{trimmedModelQuery}</span>
          </Button>
        ) : null}
      </div>
    </>
  );
}
