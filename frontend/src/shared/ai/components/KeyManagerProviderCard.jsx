import React from "react";
import {
  ChevronRight,
  Loader2,
  MoreHorizontal,
  RefreshCw,
  SlidersHorizontal,
  Trash2,
  Wifi,
} from "lucide-react";
import { Button, Chip, Field, IconButton, LinkButton, Warn } from "../../../ui/index.js";
import {
  AI_CAPABILITY_KEYS,
  AI_CAPABILITY_LABELS,
  DRAWER_CAP_FILTERS,
  aiProtocolInfo,
  compactModelCapTags,
  effectiveModelCapabilities,
  formatContextWindow,
  groupModelsByMaker,
  inferModelMaker,
  isJevModelId,
  isProviderAllowedForSlot,
  localGatewayPresetInfo,
  modelFullCapSummary,
  modelMatchesDrawerCapFilter,
  modelShortDisplayName,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerUsedSlots,
  resolveProviderVendorId,
} from "../aiProviders.js";
import { InlineKeyReplaceRow } from "./InlineKeyReplaceRow.jsx";
import { ModelCapabilityEditor } from "./ModelCapabilityEditor.jsx";
import { ModelMakerGroups } from "./ModelMakerGroups.jsx";
import { VendorMark } from "./VendorMark.jsx";
import { findBrokenSlotsForModel } from "./slotConfigHelpers.js";
import { collectProviderActiveModelIds } from "./useKeyManager.js";
import "./aiModels.css";

/** 密钥总管里的单个服务商卡片：状态、在用功能、密钥条、操作行与可展开的模型能力编辑区。 */
export function KeyManagerProviderCard({
  provider,
  snapshot,
  effectiveCatalog,
  isReadonly,
  isFocused,
  expanded,
  onToggle,
  onDirtyChange,
  isModelsOpen,
  modelSearch,
  setModelSearch,
  modelCapFilter,
  setModelCapFilter,
  makerManualByProvider,
  setMakerManualByProvider,
  editingCapKey,
  setEditingCapKey,
  manualModelValue,
  onManualModelChange,
  busyTag,
  flashKeyProviderId,
  testRes,
  testingProviderId,
  onToggleModels,
  onJumpToSlot,
  onReplaceKey,
  onEnableProvider,
  onClearKey,
  onRefreshModels,
  onTestProvider,
  onDeleteProvider,
  onAddManualModel,
  onUpdateModelCaps,
  onDeleteModel,
}) {
  const vid = resolveProviderVendorId(provider, effectiveCatalog);
  const protoInfo = aiProtocolInfo(provider.protocol);
  const presetInfo = provider.gateway_preset ? localGatewayPresetInfo(provider.gateway_preset) : null;
  const usedSlots = providerUsedSlots(snapshot, provider.id);
  const inUse = usedSlots.length > 0;
  const models = Array.isArray(provider.models) ? provider.models : [];
  const canHttpTest = protocolSupportsHttpTest(provider.protocol);
  const isStaticPresets = protocolUsesStaticModelPresets(provider.protocol);
  const needle = isModelsOpen ? modelSearch.trim().toLowerCase() : "";
  const showCapFilters = isModelsOpen && models.length > 12;
  const capFilterOptions = showCapFilters
    ? DRAWER_CAP_FILTERS
      .map((opt) => ({
        ...opt,
        count: opt.id === "all"
          ? models.length
          : models.filter((m) => modelMatchesDrawerCapFilter(m, opt.id)).length,
      }))
      .filter((opt) => opt.id === "all" || opt.count > 0)
    : [];
  const effectiveCapFilter = showCapFilters && capFilterOptions.some((o) => o.id === modelCapFilter)
    ? modelCapFilter
    : "all";
  const capFilteredModels = effectiveCapFilter === "all"
    ? models
    : models.filter((m) => modelMatchesDrawerCapFilter(m, effectiveCapFilter));
  const filteredModels = needle
    ? capFilteredModels.filter((m) => {
      if (String(m.id || "").toLowerCase().includes(needle)) return true;
      if (String(m.display_name || "").toLowerCase().includes(needle)) return true;
      if (typeof m.family === "string" && m.family.toLowerCase().includes(needle)) return true;
      const maker = inferModelMaker(m);
      return maker !== "其他" && maker.toLowerCase().includes(needle);
    })
    : capFilteredModels;
  const useGroupedPills = isModelsOpen && filteredModels.length > 12;
  const kmMakerGroups = isModelsOpen ? groupModelsByMaker(filteredModels) : [];
  const activeModelIdsOnProvider = isModelsOpen ? collectProviderActiveModelIds(snapshot, provider.id) : [];
  const activeModelSummariesOnProvider = activeModelIdsOnProvider.map((mid) => {
    const obj = models.find((m) => m.id === mid) || null;
    return { modelId: mid, label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(mid) };
  });
  const capFilterUnsupportedNote = isModelsOpen && effectiveCapFilter === "asr"
    && !isProviderAllowedForSlot("voice_asr", provider, effectiveCatalog)
    ? "该服务商协议暂不支持 MOSS 的语音识别接口，仅作目录展示。"
    : isModelsOpen && effectiveCapFilter === "tts"
      && !isProviderAllowedForSlot("voice_tts", provider, effectiveCatalog)
      ? "该服务商协议暂不支持 MOSS 的语音合成接口，仅作目录展示。"
      : "";
  const editingModelIdOnProvider = editingCapKey.startsWith(`${provider.id}::`)
    ? editingCapKey.slice(provider.id.length + 2)
    : "";
  const needsKey = provider.key_requirement === "required"
    && !provider.has_key
    && !protocolIsKeyless(provider.protocol);
  const protocol = protoInfo?.shortLabel || provider.protocol;
  const tag = [protocol, presetInfo?.label].filter((text) => text && text !== provider.name).join(" · ");

  return (
    <article
      data-km-provider-id={provider.id}
      className={`m-ai-km-card${isFocused ? " is-focused" : ""}`}
    >
      <button type="button" className="m-ai-km-card-top" aria-expanded={expanded} onClick={onToggle}>
        <VendorMark vendorId={vid} size="lg" />
        <span className="m-ai-km-card-meta">
          <strong>{provider.name}</strong>
          {(!expanded || !inUse) && (
            <small className="m-ai-km-card-sub">{inUse ? usedSlots.map((u) => u.label).join("、") : "还没用在任何功能上"}</small>
          )}
        </span>
        {(!provider.enabled || needsKey) && <span className="m-ai-km-problem">{!provider.enabled ? "已停用" : "缺少密钥"}</span>}
        <ChevronRight size={16} aria-hidden="true" />
      </button>
      {expanded && <div className="m-ai-km-details">
      {tag && <span className="m-ai-note">{tag}</span>}
      {inUse ? (
        <div className="m-ai-km-slot-pills" aria-label="在用功能">
          {usedSlots.map((u) => (
            onJumpToSlot ? (
              <Chip
                key={`${u.slotId}-${u.isFallback ? "fb" : "main"}`}
                data-km-slot-pill="clickable"
                onClick={() => {
                  onJumpToSlot(u.slotId);
                }}
              >
                {u.label}
                <ChevronRight size={12} aria-hidden="true" />
              </Chip>
            ) : (
              <Chip key={`${u.slotId}-${u.isFallback ? "fb" : "main"}`} data-km-slot-pill="static">
                {u.label}
              </Chip>
            )
          ))}
        </div>
      ) : null}

      <InlineKeyReplaceRow
        provider={provider}
        usedSlots={usedSlots}
        currentSlotId=""
        onDirtyChange={onDirtyChange}
        catalog={effectiveCatalog}
        disabled={isReadonly}
        busy={Boolean(busyTag)}
        flashDone={flashKeyProviderId === provider.id}
        onReplaceKey={onReplaceKey}
        onEnableProvider={onEnableProvider}
        onClearKey={onClearKey}
      />

      {provider.base_url && <div className="m-ai-note m-mono">地址 {provider.base_url}</div>}
      <div className="m-ai-km-card-actions">
        <Button
          variant="sec"
          size="sm"
          aria-expanded={isModelsOpen}
          onClick={onToggleModels}
        >
          {isModelsOpen ? "收起模型" : `查看模型 / 改能力 (${models.length})`}
        </Button>

        {!isReadonly && testingProviderId === provider.id ? (
          <Button
            variant="ghost"
            size="sm"
            icon={<Loader2 size={13} className="m-spinner-ic" aria-hidden="true" />}
            title="停止这次检查"
            onClick={() => void onTestProvider(provider)}
          >
            停止检查
          </Button>
        ) : null}

        {!isReadonly ? (
          <details className="m-ai-km-more" data-km-more="true">
            <summary aria-label={`更多操作：${provider.name}`}>
              <MoreHorizontal size={14} aria-hidden="true" />
              <span>更多</span>
            </summary>
            <div className="m-ai-km-more-pop">
              <Button
                variant="ghost"
                size="sm"
                busy={busyTag === `refresh-${provider.id}`}
                icon={<RefreshCw size={13} aria-hidden="true" />}
                disabled={Boolean(busyTag)}
                title={isStaticPresets ? "读取内置预设模型，不发网络请求" : "仅发 1 次免费只读请求获取模型列表"}
                onClick={(e) => {
                  e.currentTarget.closest("details")?.removeAttribute("open");
                  void onRefreshModels(provider);
                }}
              >
                {isStaticPresets ? "载入预设" : "刷新列表"}
              </Button>

              {canHttpTest ? (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={testingProviderId === provider.id
                    ? <Loader2 size={13} className="m-spinner-ic" aria-hidden="true" />
                    : <Wifi size={13} aria-hidden="true" />}
                  disabled={testingProviderId === provider.id ? false : (Boolean(busyTag) || !provider.enabled)}
                  title={testingProviderId === provider.id
                    ? "停止这次检查"
                    : "仅发 1 次免费只读请求检查账号与密钥，不测试具体模型"}
                  onClick={(e) => {
                    e.currentTarget.closest("details")?.removeAttribute("open");
                    void onTestProvider(provider);
                  }}
                >
                  {testingProviderId === provider.id ? "停止检查" : "检查账号"}
                </Button>
              ) : (
                <span className="m-ai-note m-ai-km-more-note" data-km-no-probe="true">
                  无免费账号检查，请在语音中心测试模型
                </span>
              )}
            </div>
          </details>
        ) : null}

        <span className="m-ai-grow" />

        {!isReadonly ? (
          <Button
            variant="ghost"
            size="sm"
            className="m-ai-km-del-btn"
            icon={<Trash2 size={13} aria-hidden="true" />}
            disabled={Boolean(busyTag)}
            title={`删除 ${provider.name}`}
            onClick={() => void onDeleteProvider(provider)}
          >
            删除
          </Button>
        ) : null}
      </div>

      {testRes ? (
        <p className={`m-ai-note${testRes.ok ? " is-ok" : " is-warn"}`} role="status">
          {testRes.text}
        </p>
      ) : null}

      {isModelsOpen ? (
        <div className="m-ai-km-models-pane">
          <div data-km-models-toolbar="true">
            <Field
              type="search"
              aria-label="筛选模型"
              value={modelSearch}
              placeholder={`筛选模型（共 ${models.length} 个）`}
              onChange={setModelSearch}
            />
          </div>

          {showCapFilters ? (
            <div
              className="m-ai-km-cap-filters"
              role="radiogroup"
              aria-label="按能力筛选模型"
              data-km-cap-filters={provider.id}
            >
              {capFilterOptions.map((opt) => {
                const selected = effectiveCapFilter === opt.id;
                return (
                  <Chip
                    key={opt.id}
                    role="radio"
                    aria-checked={selected}
                    active={selected}
                    data-km-cap-filter={opt.id}
                    onClick={() => setModelCapFilter(opt.id)}
                  >
                    {opt.label} {opt.count}
                  </Chip>
                );
              })}
            </div>
          ) : null}

          {capFilterUnsupportedNote ? (
            <Warn tone="info" role="note" data-km-cap-unsupported={effectiveCapFilter === "asr" ? "voice_asr" : "voice_tts"}>
              {capFilterUnsupportedNote}
            </Warn>
          ) : null}

          {!isReadonly ? (
            <div className="m-ai-km-manual-row" data-manual-model-row="true">
              <Field
                type="text"
                inputClassName="m-mono"
                placeholder="手动添加模型 ID…"
                value={manualModelValue}
                disabled={Boolean(busyTag)}
                onChange={onManualModelChange}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && String(manualModelValue || "").trim()) {
                    e.preventDefault();
                    void onAddManualModel(provider);
                  }
                }}
              />
              <Button
                variant="ghost"
                size="sm"
                disabled={Boolean(busyTag) || !String(manualModelValue || "").trim()}
                onClick={() => void onAddManualModel(provider)}
              >
                添加
              </Button>
            </div>
          ) : null}

          {filteredModels.length === 0 ? (
            <p className="m-ai-note">
              {models.length === 0 ? "暂无已收录模型，可点「刷新」或上方手填添加。" : "没有匹配的模型。"}
            </p>
          ) : (
            <div className="m-ai-model-list">
              <ModelMakerGroups
                providerId={provider.id}
                groups={kmMakerGroups}
                totalCount={filteredModels.length}
                useCompactPills={useGroupedPills}
                hasSearchQuery={Boolean(needle)}
                anchorModelIds={activeModelIdsOnProvider}
                groupActiveSummaries={activeModelSummariesOnProvider}
                groupDataAttr="data-km-maker-group"
                editingModelId={isReadonly ? "" : editingModelIdOnProvider}
                manualByProvider={makerManualByProvider}
                onManualByProviderChange={setMakerManualByProvider}
                renderModel={(model, group) => {
                  const capKey = `${provider.id}::${model.id}`;
                  const capOpen = editingCapKey === capKey;
                  const ctxLabel = formatContextWindow(model.context_window);
                  const isInUseModel = activeModelIdsOnProvider.includes(model.id);

                  if (useGroupedPills) {
                    const shortName = modelShortDisplayName(model);
                    const isDuplicate = group.duplicateNames.has(shortName.toLowerCase());
                    const capTags = compactModelCapTags(model, { inDrawer: true });
                    const fullTitle = modelFullCapSummary(model);
                    return (
                      <div
                        key={model.id}
                        className={`m-ai-mpill${isInUseModel ? " is-active" : ""}`}
                        data-km-model-id={model.id}
                        data-compact-pill="true"
                      >
                        <button
                          type="button"
                          className="m-ai-mpill-pick"
                          title={fullTitle}
                          aria-label={fullTitle}
                          disabled={isReadonly || Boolean(busyTag)}
                          aria-expanded={capOpen}
                          onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                        >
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
                          <>
                            <button
                              type="button"
                              className={`m-ai-mpill-cap-btn${capOpen ? " is-open" : ""}`}
                              data-cap-btn="true"
                              aria-expanded={capOpen}
                              aria-label={`修改 ${model.id} 能力`}
                              title={capOpen ? "收起能力编辑" : "改能力"}
                              disabled={Boolean(busyTag)}
                              onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                            >
                              <SlidersHorizontal size={11} aria-hidden="true" />
                            </button>
                            <button
                              type="button"
                              className="m-ai-mpill-cap-btn is-danger"
                              aria-label={`移除 ${model.id}`}
                              title={`移除 ${model.id}`}
                              disabled={Boolean(busyTag)}
                              onClick={() => void onDeleteModel(provider, model)}
                            >
                              <Trash2 size={11} aria-hidden="true" />
                            </button>
                          </>
                        ) : null}
                      </div>
                    );
                  }

                  const effCaps = effectiveModelCapabilities(model);
                  const brokenSlots = capOpen ? findBrokenSlotsForModel(snapshot, provider.id, model) : [];
                  return (
                    <div
                      key={model.id}
                      className={`m-ai-model-row${isInUseModel ? " is-active" : ""}`}
                      data-km-model-id={model.id}
                    >
                      <div className="m-ai-model-main m-ai-km-model-row-main">
                        <div className="m-ai-km-model-info">
                          <span className="m-ai-model-id m-mono">{model.id}</span>
                          <span className="m-ai-cap-badges">
                            {ctxLabel ? <span className="m-ai-cap-tag m-mono">{ctxLabel}</span> : null}
                            {effCaps.length > 0 ? (
                              effCaps.map((c) => (
                                <span key={c} className="m-ai-cap-tag">
                                  {AI_CAPABILITY_LABELS[c] || c}
                                </span>
                              ))
                            ) : isJevModelId(model.id) ? (
                              <span className="m-ai-cap-tag is-hit">Jev 决策</span>
                            ) : (
                              <span className="m-ai-cap-tag">未标注</span>
                            )}
                          </span>
                        </div>
                        {!isReadonly ? (
                          <div className="m-ai-km-model-btns">
                            <Button
                              variant="ghost"
                              size="sm"
                              icon={<SlidersHorizontal size={12} aria-hidden="true" />}
                              aria-expanded={capOpen}
                              disabled={Boolean(busyTag)}
                              onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                            >
                              {capOpen ? "完成" : "改能力"}
                            </Button>
                            <IconButton
                              shape="square"
                              size="sm"
                              label={`移除 ${model.id}`}
                              disabled={Boolean(busyTag)}
                              onClick={() => void onDeleteModel(provider, model)}
                            >
                              <Trash2 size={13} aria-hidden="true" />
                            </IconButton>
                          </div>
                        ) : null}
                      </div>
                      {capOpen ? (
                        <ModelCapabilityEditor
                          model={model}
                          affectedBrokenSlots={brokenSlots}
                          disabled={isReadonly}
                          busy={Boolean(busyTag)}
                          onToggleCap={(cap) => {
                            const nextSet = new Set(effectiveModelCapabilities(model));
                            if (nextSet.has(cap)) nextSet.delete(cap);
                            else nextSet.add(cap);
                            const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                            void onUpdateModelCaps(provider, model, nextOverrides);
                          }}
                          onResetOverrides={() => void onUpdateModelCaps(provider, model, null)}
                        />
                      ) : null}
                    </div>
                  );
                }}
                renderGroupCapEditor={(editingModel) => {
                  const brokenSlots = findBrokenSlotsForModel(snapshot, provider.id, editingModel);
                  return (
                    <div className="m-ai-maker-cap-panel" data-editing-model-id={editingModel.id}>
                      <div className="m-ai-maker-cap-head">
                        <span className="m-mono">{editingModel.id}</span>
                        <LinkButton onClick={() => setEditingCapKey("")}>完成</LinkButton>
                      </div>
                      <ModelCapabilityEditor
                        model={editingModel}
                        affectedBrokenSlots={brokenSlots}
                        disabled={isReadonly}
                        busy={Boolean(busyTag)}
                        onToggleCap={(cap) => {
                          const nextSet = new Set(effectiveModelCapabilities(editingModel));
                          if (nextSet.has(cap)) nextSet.delete(cap);
                          else nextSet.add(cap);
                          const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                          void onUpdateModelCaps(provider, editingModel, nextOverrides);
                        }}
                        onResetOverrides={() => void onUpdateModelCaps(provider, editingModel, null)}
                      />
                    </div>
                  );
                }}
              />
            </div>
          )}
        </div>
      ) : null}
      </div>}
    </article>
  );
}
