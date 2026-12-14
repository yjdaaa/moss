import React, { useState } from "react";
import {
  DRAW_LAYER_SPECS,
  effectiveLayerAir,
  hasLayerManualOverride,
  layerModeReadonlyLabel,
  resolveAirAssistToggleView,
  resolveLayerRecommendation,
  validateLayerParams,
} from "../../drawLayers.js";
import { MANUAL_LIMITS } from "../../workbenchParams.js";

/**
 * 创作画板独立图层面板（技术书 r95 / r96，S3）：
 * - 默认收起在生成参数区，有元素归层时自动展开；
 * - 固定三行“图片雕刻 / 矢量雕刻 / 切割”，显示成员数、只读刻法说明、功率 %、速度 mm/min、遍数与气泵开关；
 * - 选中画布元素后点击「放入图片雕刻 / 放入矢量雕刻 / 放入切割」显式归层（位图禁入矢量雕刻与切割并说明原因）。
 */
export function DrawLayersPanel({
  open = false,
  onToggleOpen,
  layersState,
  membership,
  assignButtons,
  layerRecs = {},
  airCapability = null,
  engraveVectorStyle = "outline",
  surfaceOnlyMaterial = false,
  onAssignLayer,
  onUnassignSelected,
  onClearLayer,
  onUpdateLayerParam,
  onResetLayerParams,
}) {
  const [expandedEmpty, setExpandedEmpty] = useState({});
  const airView = resolveAirAssistToggleView(airCapability);
  const summaryParts = DRAW_LAYER_SPECS
    .filter((spec) => (membership?.counts?.[spec.kind] || 0) > 0)
    .map((spec) => `${spec.shortLabel} ${membership.counts[spec.kind]}`);
  const summaryText = summaryParts.length > 0
    ? summaryParts.join(" · ")
    : "未分层（按单一刻法）";

  return (
    <details className="fill-options draw-layers-panel" id="draw-layers-panel" open={open}>
      <summary
        id="draw-layers-summary"
        onClick={(event) => {
          event.preventDefault();
          onToggleOpen?.(!open);
        }}
      >
        <span className="fill-options-title">图层（先雕后切）</span>
        <span className="fill-options-summary" id="draw-layers-summary-text">{summaryText}</span>
      </summary>

      <div className="draw-layers-body">
        <div className="draw-layers-assign" id="draw-layers-assign">
          <div className="draw-layers-assign-btns">
            {DRAW_LAYER_SPECS.map((spec) => {
              const btnState = assignButtons?.[spec.kind] || { disabled: true, reason: "" };
              return (
                <button
                  key={spec.kind}
                  type="button"
                  id={`draw-layer-assign-${spec.kind}`}
                  className="btn btn-ghost draw-layer-assign-btn"
                  disabled={btnState.disabled}
                  title={btnState.reason || undefined}
                  onClick={() => onAssignLayer?.(spec.kind)}
                >
                  {spec.assignLabel}
                </button>
              );
            })}
            {assignButtons?.hasAssignedInSelection ? (
              <button
                type="button"
                id="draw-layer-unassign"
                className="btn btn-ghost draw-layer-assign-btn"
                onClick={() => onUnassignSelected?.()}
              >
                移出图层
              </button>
            ) : null}
          </div>
          {assignButtons?.disableNotice ? (
            <div className="draw-layers-hint is-warn" id="draw-layer-assign-reason" role="status">
              {assignButtons.disableNotice}
            </div>
          ) : assignButtons?.selectedCount > 0 ? (
            <div className="draw-layers-hint" id="draw-layer-assign-reason">
              已选中 {assignButtons.selectedCount} 个元素，点上方按钮放入图层
            </div>
          ) : (
            <div className="draw-layers-hint" id="draw-layer-assign-reason">
              在画布上选中元素后放入对应图层；未放任何元素时按单一刻法生成
            </div>
          )}
        </div>

        {membership?.unassignedNotice ? (
          <div className="draw-layers-unassigned" id="draw-layer-unassigned-notice" role="status">
            未归层 {membership.unassignedCount} 个：{membership.unassignedNotice}
          </div>
        ) : null}

        <div className="draw-layers-list">
          {DRAW_LAYER_SPECS.map((spec) => {
            const count = membership?.counts?.[spec.kind] || 0;
            const entry = layersState?.[spec.kind];
            const rec = resolveLayerRecommendation(spec.kind, layerRecs);
            const isManual = hasLayerManualOverride(entry);
            const validation = validateLayerParams(entry, rec);
            const airChecked = effectiveLayerAir(spec.kind, entry?.air, airCapability);
            const modeDesc = layerModeReadonlyLabel(spec.kind, { engraveVectorStyle });
            const isCollapsedEmpty = count === 0 && !isManual && !expandedEmpty[spec.kind];

            return (
              <div
                key={spec.kind}
                className={`draw-layer-row${count > 0 ? " is-active" : ""}${isCollapsedEmpty ? " is-empty" : ""}`}
                data-layer-kind={spec.kind}
                id={`draw-layer-row-${spec.kind}`}
              >
                <div className="draw-layer-row-head">
                  <strong className="draw-layer-name">{spec.label}</strong>
                  <span className="draw-layer-count mono" id={`draw-layer-count-${spec.kind}`}>
                    {count} 个
                  </span>
                  {!isCollapsedEmpty ? (
                    <span className="draw-layer-mode" id={`draw-layer-mode-${spec.kind}`}>
                      {modeDesc}
                    </span>
                  ) : null}
                  {isManual ? (
                    <span className="ob-pill ob-pill--warn draw-layer-manual-tag" id={`draw-layer-manual-${spec.kind}`}>
                      已手动改
                    </span>
                  ) : null}
                  {isManual ? (
                    <button
                      type="button"
                      id={`draw-layer-reset-${spec.kind}`}
                      className="btn btn-ghost draw-layer-clear-btn"
                      onClick={() => onResetLayerParams?.(spec.kind)}
                    >
                      恢复推荐值
                    </button>
                  ) : null}
                  {count > 0 ? (
                    <button
                      type="button"
                      id={`draw-layer-clear-${spec.kind}`}
                      className="btn btn-ghost draw-layer-clear-btn"
                      onClick={() => onClearLayer?.(spec.kind)}
                    >
                      清空
                    </button>
                  ) : !isManual ? (
                    <button
                      type="button"
                      id={`draw-layer-expand-${spec.kind}`}
                      className="btn btn-ghost draw-layer-clear-btn"
                      onClick={() => setExpandedEmpty((prev) => ({ ...prev, [spec.kind]: !prev[spec.kind] }))}
                    >
                      {isCollapsedEmpty ? "+ 参数" : "收起"}
                    </button>
                  ) : null}
                  <label
                    className={`checkbox-row draw-layer-air${!airView.canEnable ? " is-disabled" : ""}`}
                    title={airView.disabledReason || `开启${spec.label}气泵（${airView.command}）`}
                  >
                    <input
                      type="checkbox"
                      id={`draw-layer-air-${spec.kind}`}
                      checked={airChecked}
                      disabled={!airView.canEnable}
                      onChange={(event) => onUpdateLayerParam?.(spec.kind, { air: event.target.checked })}
                    />
                    <span>{airView.canEnable ? `气泵 (${airView.command})` : "气泵"}</span>
                  </label>
                </div>

                {!isCollapsedEmpty ? (
                  <div className="draw-layer-row-params">
                    <label>
                      <span>功率 %</span>
                      <input
                        className="text-input"
                        id={`draw-layer-power-${spec.kind}`}
                        type="number"
                        inputMode="decimal"
                        min={MANUAL_LIMITS.power.min}
                        max={MANUAL_LIMITS.power.max}
                        value={validation.inputs.power}
                        onChange={(event) => onUpdateLayerParam?.(spec.kind, { power: event.target.value })}
                      />
                    </label>
                    <label>
                      <span>速度 mm/min</span>
                      <input
                        className="text-input"
                        id={`draw-layer-feed-${spec.kind}`}
                        type="number"
                        inputMode="numeric"
                        step="10"
                        min={MANUAL_LIMITS.feed.min}
                        max={MANUAL_LIMITS.feed.max}
                        value={validation.inputs.feed}
                        onChange={(event) => onUpdateLayerParam?.(spec.kind, { feed: event.target.value })}
                      />
                    </label>
                    <label>
                      <span>遍数</span>
                      <input
                        className="text-input"
                        id={`draw-layer-passes-${spec.kind}`}
                        type="number"
                        inputMode="numeric"
                        min={MANUAL_LIMITS.passes.min}
                        max={MANUAL_LIMITS.passes.max}
                        value={validation.inputs.passes}
                        onChange={(event) => onUpdateLayerParam?.(spec.kind, { passes: event.target.value })}
                      />
                    </label>
                  </div>
                ) : null}

                {!rec.hasRec && !isManual ? (
                  <div className="draw-layers-hint is-warn" id={`draw-layer-no-rec-${spec.kind}`}>
                    {spec.kind === "cut" && surfaceOnlyMaterial
                      ? "表面通用材料不支持切割，没有推荐参数"
                      : "没有推荐参数，请手动填写功率、速度与遍数"}
                  </div>
                ) : null}

                {!validation.valid && (count > 0 || isManual) ? (
                  <div className="draw-layer-error" id={`draw-layer-error-${spec.kind}`} role="alert">
                    {validation.firstError}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>

        <div className="draw-layers-air-note" id="draw-layers-air-status">
          {airView.canEnable
            ? `气泵就绪（${airView.command}）· 空跑模式下气泵照常开关`
            : `气泵不可用：${airView.disabledReason}（空跑模式下若连接带气泵机器亦照常开关）`}
        </div>
      </div>
    </details>
  );
}
