import React, { useState } from "react";
import {
  DRAW_LAYER_SPECS,
  effectiveLayerAir,
  hasLayerManualOverride,
  layerModeReadonlyLabel,
  resolveAirAssistToggleView,
  resolveLayerRecommendation,
  validateLayerParams,
} from "../../features/draw/drawLayers.js";
import { Button, CardBlock, Disclosure, Field, LinkButton, Row, Switch } from "../../ui/index.js";
import { MANUAL_LIMITS } from "../../shared/engrave/workbenchParams.js";

const AIR_NOTES = {
  present: "刻的时候吹气，少发黑；空跑时也会吹",
  absent: "这台机器没有接气泵",
  unknown: "机器没说有没有气泵，先不能开",
};

/** 分层刻：一张画里有的刻、有的切时用。固定先刻图片、再刻线条、最后切；每层各有功率、速度、遍数和吹气。 */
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
  const [shownEmpty, setShownEmpty] = useState({});
  const airView = resolveAirAssistToggleView(airCapability);
  const summary = DRAW_LAYER_SPECS
    .filter(({ kind }) => (membership?.counts?.[kind] || 0) > 0)
    .map(({ kind, shortLabel }) => `${shortLabel} ${membership.counts[kind]}`)
    .join(" · ") || "没分";
  const field = (kind, key, value, label, props) => (
    <Field id={`draw-layer-${key}-${kind}`} type="number" label={label} value={value}
      onChange={(next) => onUpdateLayerParam?.(kind, { [key]: next })} {...MANUAL_LIMITS[key]} {...props} />
  );

  return (
    <Disclosure id="draw-layers-panel" title="分层刻（先刻后切）" keepMounted open={open} onOpenChange={onToggleOpen}
      summary={<span id="draw-layers-summary-text">{summary}</span>}>
      <CardBlock className="m-draw-assign" id="draw-layers-assign">
        <p id="draw-layer-assign-reason" role="status">
          {assignButtons?.disableNotice
            || (assignButtons?.selectedCount > 0 ? `选中的 ${assignButtons.selectedCount} 个图形，放进哪一层？` : "先在画布上选中图形，再放进某一层")}
        </p>
        <div>
          {DRAW_LAYER_SPECS.map(({ kind, assignLabel }) => {
            const state = assignButtons?.[kind] || { disabled: true, reason: "" };
            return <Button key={kind} size="sm" id={`draw-layer-assign-${kind}`} disabled={state.disabled} title={state.reason || undefined}
              onClick={() => onAssignLayer?.(kind)}>{assignLabel}</Button>;
          })}
          {assignButtons?.hasAssignedInSelection && <Button size="sm" id="draw-layer-unassign" onClick={() => onUnassignSelected?.()}>移出图层</Button>}
        </div>
        {membership?.unassignedNotice && <p className="is-warn" id="draw-layer-unassigned-notice" role="status">
          还有 {membership.unassignedCount} 个：{membership.unassignedNotice}
        </p>}
      </CardBlock>

      {DRAW_LAYER_SPECS.map(({ kind, label }) => {
        const count = membership?.counts?.[kind] || 0;
        const entry = layersState?.[kind];
        const rec = resolveLayerRecommendation(kind, layerRecs);
        const manual = hasLayerManualOverride(entry);
        const checked = validateLayerParams(entry, rec);
        const expanded = count > 0 || manual || shownEmpty[kind];
        return (
          <div key={kind} className="m-draw-layer" data-layer-kind={kind} id={`draw-layer-row-${kind}`}>
            <Row title={<>{label} <span id={`draw-layer-count-${kind}`}>{count} 个</span></>}
              subtitle={expanded ? <>
                <span id={`draw-layer-mode-${kind}`}>{layerModeReadonlyLabel(kind, { engraveVectorStyle })}</span>
                {manual && <span id={`draw-layer-manual-${kind}`}> · 已手动改</span>}
              </> : null}
              trailing={<>
                {manual && <LinkButton id={`draw-layer-reset-${kind}`} onClick={() => onResetLayerParams?.(kind)}>恢复推荐值</LinkButton>}
                {count > 0 ? <LinkButton id={`draw-layer-clear-${kind}`} onClick={() => onClearLayer?.(kind)}>清空</LinkButton>
                  : !manual && <LinkButton id={`draw-layer-expand-${kind}`}
                    onClick={() => setShownEmpty((prev) => ({ ...prev, [kind]: !prev[kind] }))}>{expanded ? "收起" : "设置"}</LinkButton>}
              </>} />
            <div hidden={!expanded}>
              <div className="m-draw-grid3">
                {field(kind, "power", checked.inputs.power, "功率", { unit: "%", inputMode: "decimal" })}
                {field(kind, "feed", checked.inputs.feed, "速度", { unit: "mm/min", inputMode: "numeric", step: 10 })}
                {field(kind, "passes", checked.inputs.passes, "刻几遍", { inputMode: "numeric" })}
              </div>
              {!rec.hasRec && !manual && <p className="m-gnote" id={`draw-layer-no-rec-${kind}`}>
                {kind === "cut" && surfaceOnlyMaterial ? "这种材料只刻表面，不能切，没有推荐参数" : "没有推荐参数，请自己填功率、速度和遍数"}
              </p>}
              {!checked.valid && (count > 0 || manual) && <p className="m-gnote is-warn" id={`draw-layer-error-${kind}`} role="alert">{checked.firstError}</p>}
              <Row title="吹气" disabled={!airView.canEnable} trailing={
                <Switch id={`draw-layer-air-${kind}`} label={`${label}吹气`} disabled={!airView.canEnable}
                  checked={effectiveLayerAir(kind, entry?.air, airCapability)} onChange={(air) => onUpdateLayerParam?.(kind, { air })} />
              } />
            </div>
          </div>
        );
      })}
      <p className="m-gnote" id="draw-layers-air-status">吹气：{AIR_NOTES[airView.state]}{airView.command ? `（${airView.command}）` : ""}</p>
    </Disclosure>
  );
}
