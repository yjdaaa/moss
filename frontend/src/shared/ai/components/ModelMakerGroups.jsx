// 共享出品方（研发方）分组、折叠与一键全收/全展组件：
// 供 InlineSlotConfigurator 与 KeyManagerDrawer 共同复用，保持完全一致的开合记忆、搜索自动展开与锚点摘要体验。
import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";

/**
 * 出品方分组容器（Neon 曜石质感）：
 * - 仅 1 个出品方时不渲染组头与批量开关，直出模型；
 * - >= 2 个出品方时：<= 12 个模型默认全展开；> 12 个模型保留首次展开的组，同时展开当前锚点所在组；
 * - 有搜索词时强制展开全部命中组，清空后恢复用户手动/默认开合状态；
 * - 开合记忆按 `providerId` 保留在组件内存态，切换服务商互不干扰；
 * - 含在用/待确认模型的组被收起时，组头右侧直接展示紧凑摘要徽标。
 */
export function ModelMakerGroups({
  providerId = "",
  groups = [],
  summary = "",
  totalCount = 0,
  useCompactPills = false,
  hasSearchQuery = false,
  anchorModelIds = [],
  activeSummary = null,
  pendingSummary = null,
  groupActiveSummaries = null,
  groupDataAttr = "data-maker-group",
  editingModelId = "",
  revealNonce = 0,
  revealModelIds = [],
  manualByProvider: controlledManualByProvider,
  onManualByProviderChange,
  renderModel,
  renderGroupCapEditor,
}) {
  // 按 providerId 保留各出品方的手动开合状态：{ [providerId]: { [maker]: boolean } }
  const [internalManualByProvider, setInternalManualByProvider] = useState({});
  // 按 providerId 固定 >12 模型首次计算出的默认展开出品方基线，避免用户点选新模型时原首组突然收起导致列表跳动
  const [initialOpenByProvider, setInitialOpenByProvider] = useState({});
  const manualByProvider = controlledManualByProvider !== undefined
    ? controlledManualByProvider
    : internalManualByProvider;
  const setManualByProvider = onManualByProviderChange || setInternalManualByProvider;
  const prevRevealNonceRef = useRef(0);

  const safeGroups = useMemo(
    () => (Array.isArray(groups) ? groups.filter((g) => g && Array.isArray(g.models) && g.models.length > 0) : []),
    [groups],
  );
  const effectiveTotal = totalCount > 0
    ? totalCount
    : safeGroups.reduce((sum, g) => sum + g.models.length, 0);

  const anchorSet = useMemo(() => {
    const set = new Set();
    if (anchorModelIds instanceof Set) {
      for (const id of anchorModelIds) {
        if (id) set.add(id);
      }
    } else if (Array.isArray(anchorModelIds)) {
      for (const id of anchorModelIds) {
        if (id) set.add(id);
      }
    }
    return set;
  }, [anchorModelIds]);

  const providerKey = providerId || "__default__";
  const defaultOpenMakers = useMemo(() => {
    const open = new Set();
    if (safeGroups.length <= 1 || effectiveTotal <= 12) {
      for (const g of safeGroups) open.add(g.maker);
      return open;
    }
    const frozen = initialOpenByProvider[providerKey];
    const baseline = new Set(Array.isArray(frozen) ? frozen : []);
    for (const g of safeGroups) {
      if (baseline.has(g.maker) || g.models.some((m) => anchorSet.has(m.id))) {
        open.add(g.maker);
      }
    }
    // 首次无锚点或原有组均已消失时，默认展开第一组。
    if (open.size === 0 && safeGroups[0]) {
      open.add(safeGroups[0].maker);
    }
    return open;
  }, [safeGroups, effectiveTotal, anchorSet, initialOpenByProvider, providerKey]);

  const manualMap = useMemo(
    () => manualByProvider[providerKey] || {},
    [manualByProvider, providerKey],
  );

  // 首次为该 providerId 渲染 >12 模型多出品方时固化初始默认展开基线
  useEffect(() => {
    if (hasSearchQuery || safeGroups.length <= 1 || effectiveTotal <= 12) return;
    if (Array.isArray(initialOpenByProvider[providerKey]) && initialOpenByProvider[providerKey].length > 0) {
      return;
    }
    const baseline = [...defaultOpenMakers];
    if (baseline.length === 0) return;
    setInitialOpenByProvider((prev) => {
      if (Array.isArray(prev[providerKey]) && prev[providerKey].length > 0) return prev;
      return { ...prev, [providerKey]: baseline };
    });
  }, [hasSearchQuery, safeGroups.length, effectiveTotal, initialOpenByProvider, providerKey, defaultOpenMakers]);

  // 手填模型添加后定位时，确保包含目标锚点模型的出品方组处于展开状态
  useEffect(() => {
    if (revealNonce <= 0 || revealNonce === prevRevealNonceRef.current) return;
    prevRevealNonceRef.current = revealNonce;
    const ids = new Set((Array.isArray(revealModelIds) ? revealModelIds : []).filter(Boolean));
    if (ids.size === 0) return;
    const targetMakers = safeGroups
      .filter((g) => g.models.some((m) => ids.has(m.id)))
      .map((g) => g.maker);
    if (targetMakers.length === 0) return;
    setManualByProvider((prev) => {
      const curr = prev[providerKey] || {};
      let changed = false;
      const next = { ...curr };
      for (const maker of targetMakers) {
        if (next[maker] !== true) {
          next[maker] = true;
          changed = true;
        }
      }
      return changed ? { ...prev, [providerKey]: next } : prev;
    });
  }, [revealNonce, revealModelIds, safeGroups, providerKey, setManualByProvider]);

  if (safeGroups.length === 0) return null;

  // 仅 1 个出品方（如直连 Kimi / 阿里云百炼纯 Qwen）：不显组头与批量开关，点开服务商直接见模型
  if (safeGroups.length === 1) {
    const onlyGroup = safeGroups[0];
    const editingModel = editingModelId
      ? onlyGroup.models.find((m) => m.id === editingModelId) || null
      : null;
    return (
      <div
        className="ai-inline-maker-group is-single-maker"
        data-single-maker={onlyGroup.maker}
      >
        {summary ? (
          <div className="ai-inline-maker-toolbar"><span className="ai-inline-count">{summary}</span></div>
        ) : null}
        {useCompactPills ? (
          <div className="ai-inline-pill-grid">
            {onlyGroup.models.map((model) => renderModel(model, onlyGroup))}
          </div>
        ) : (
          <div className="ai-inline-maker-rows">
            {onlyGroup.models.map((model) => renderModel(model, onlyGroup))}
          </div>
        )}
        {useCompactPills && editingModel && renderGroupCapEditor
          ? renderGroupCapEditor(editingModel, onlyGroup)
          : null}
      </div>
    );
  }

  const isGroupOpen = (maker) => {
    if (hasSearchQuery) return true;
    if (Object.prototype.hasOwnProperty.call(manualMap, maker)) {
      return Boolean(manualMap[maker]);
    }
    return defaultOpenMakers.has(maker);
  };

  const allExpanded = safeGroups.every((g) => isGroupOpen(g.maker));

  const handleToggleGroup = (maker) => {
    if (hasSearchQuery) return;
    const currentlyOpen = isGroupOpen(maker);
    setManualByProvider((prev) => ({
      ...prev,
      [providerKey]: {
        ...(prev[providerKey] || {}),
        [maker]: !currentlyOpen,
      },
    }));
  };

  const handleBatchToggle = () => {
    if (hasSearchQuery) return;
    const targetOpen = !allExpanded;
    setManualByProvider((prev) => {
      const nextMap = { ...(prev[providerKey] || {}) };
      for (const g of safeGroups) {
        nextMap[g.maker] = targetOpen;
      }
      return {
        ...prev,
        [providerKey]: nextMap,
      };
    });
  };

  const renderCollapsedBadges = (group) => {
    const badges = [];
    const modelIdsInGroup = new Set(group.models.map((m) => m.id));

    if (pendingSummary?.modelId && modelIdsInGroup.has(pendingSummary.modelId)) {
      badges.push(
        <span
          key="pending"
          className="ai-inline-maker-badge is-pending"
          data-maker-summary="pending"
          title={`待确认 · ${pendingSummary.label}`}
        >
          待确认 · {pendingSummary.label}
        </span>,
      );
    }

    if (activeSummary?.modelId && modelIdsInGroup.has(activeSummary.modelId)) {
      const tag = activeSummary.badgeLabel || "正在用";
      badges.push(
        <span
          key="active"
          className={`ai-inline-maker-badge${activeSummary.isOverride ? " is-override" : " is-active"}`}
          data-maker-summary={activeSummary.isOverride ? "cloud-selected" : "active"}
          data-bound-state={tag}
          title={`${tag} · ${activeSummary.label}`}
        >
          {tag} · {activeSummary.label}
        </span>,
      );
    }

    if (!activeSummary && Array.isArray(groupActiveSummaries) && groupActiveSummaries.length > 0) {
      const matchedActive = groupActiveSummaries.filter((item) => item?.modelId && modelIdsInGroup.has(item.modelId));
      if (matchedActive.length > 0) {
        const first = matchedActive[0];
        const text = matchedActive.length === 1
          ? `在用 · ${first.label}`
          : `在用 · ${first.label} 等 ${matchedActive.length} 个`;
        badges.push(
          <span
            key="drawer-active"
            className="ai-inline-maker-badge is-active"
            data-maker-summary="active"
            title={matchedActive.map((item) => item.label).join("、")}
          >
            {text}
          </span>,
        );
      }
    }

    return badges.length > 0 ? <span className="ai-inline-maker-badges">{badges}</span> : null;
  };

  return (
    <div className="ai-inline-maker-groups" data-maker-groups-provider={providerId || undefined}>
      <div className="ai-inline-maker-toolbar">
        <span className="ai-inline-count">{summary || `${safeGroups.length} 个出品方`}</span>
        {!hasSearchQuery ? (
          <button
            type="button"
            className="ai-inline-maker-batch-btn"
            data-maker-batch-toggle={allExpanded ? "collapse" : "expand"}
            aria-label={allExpanded ? "全部收起出品方分组" : "全部展开出品方分组"}
            onClick={handleBatchToggle}
          >
            {allExpanded ? "全部收起" : "全部展开"}
          </button>
        ) : null}
      </div>

      {safeGroups.map((group) => {
        const isOpen = isGroupOpen(group.maker);
        const editingModel = isOpen && editingModelId
          ? group.models.find((m) => m.id === editingModelId) || null
          : null;
        const sectionAttr = { [groupDataAttr]: group.maker };
        return (
          <section
            key={group.maker}
            className={`ai-inline-maker-group${isOpen ? " is-open" : " is-collapsed"}`}
            data-maker-expanded={isOpen ? "true" : "false"}
            {...sectionAttr}
          >
            <button
              type="button"
              className={`ai-inline-maker-head-btn${useCompactPills ? "" : " is-subtle"}${isOpen ? " is-open" : ""}`}
              aria-expanded={isOpen}
              data-maker-group-toggle={group.maker}
              disabled={hasSearchQuery}
              onClick={() => handleToggleGroup(group.maker)}
            >
              <ChevronRight size={13} className="ai-inline-maker-chev" aria-hidden="true" />
              <span className="ai-inline-maker-title">{group.maker}</span>
              <span className="ai-inline-maker-count">{group.models.length}</span>
              {!isOpen ? renderCollapsedBadges(group) : null}
            </button>

            {isOpen ? (
              useCompactPills ? (
                <>
                  <div className="ai-inline-pill-grid">
                    {group.models.map((model) => renderModel(model, group))}
                  </div>
                  {editingModel && renderGroupCapEditor
                    ? renderGroupCapEditor(editingModel, group)
                    : null}
                </>
              ) : (
                <div className="ai-inline-maker-rows">
                  {group.models.map((model) => renderModel(model, group))}
                </div>
              )
            ) : null}
          </section>
        );
      })}
    </div>
  );
}
