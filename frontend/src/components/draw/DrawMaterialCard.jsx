import React from "react";
import { RefreshCw } from "lucide-react";
import { isReadOnlyReferenceClient } from "../../authSession.js";
import {
  formatWorkspaceLimitsLabel,
  workspaceLimitsExceedsHardwareWarning,
} from "../../deviceConnection.js";
import {
  DRAW_IMAGE_STRATEGIES,
  availableDrawVectorStyles,
  effectiveDrawVectorStyle,
  normalizeDrawImageStrategy,
} from "../../drawConnection.js";
import { materialLayerHint } from "../../fillOptions.js";
import { formatParamSourceLabel } from "../../machineMaterials.js";
import { CUSTOM_OPTION_LABEL, CUSTOM_OPTION_VALUE, findMaterialOption } from "../../materialSelectState.js";
import { IMAGE_PRESET_HINTS, detectImagePreset } from "../../qualityPresets.js";
import {
  IMAGE_INTERVAL_SCALE_LIMITS,
  IMAGE_MODE_OPTIONS,
  MANUAL_LIMITS,
  imageModeFields,
  normalizeImageMode,
} from "../../workbenchParams.js";
import EngraveRouteSwitch from "../EngraveRouteSwitch.jsx";
import FillOptionsPanel from "../FillOptionsPanel.jsx";
import QualityPresetBar from "../QualityPresetBar.jsx";
import { DrawLayersPanel } from "./DrawLayersPanel.jsx";
import {
  CUT_MATERIAL_SETTING_KEYS,
  SCAN_MATERIAL_SETTING_KEYS,
  fillPanelShowsScan,
  resolveEngraveLayerVectorStyle,
} from "../../drawLayers.js";

/**
 * 创意画板 ① 材料与尺寸卡：材料库 / 自定义材料、厚度、尺寸、雕刻路线、填充设置与这次自定义功率速度。原样搬自 pages/DrawPage.jsx（2026-11-16 按职责拆分）。
 * 2026-11-17（技术书 r45）：“生成策略”下拉去掉矢量，改为雕刻路线开关（与工作台、语音同一个值）；矢量时显示只刻选中的图形与
 * 填充设置，转图片时选“转图片方式”（光栅扫描 / 轮廓描边），光栅扫描另有转换方式与质量预设。`drawMode` 是实际请求的 mode。
 */
export function DrawMaterialCard({
  panel = "craft",
  form,
  updateForm,
  drawMode,
  engraveRoute,
  setEngraveRoute,
  engraveRouteSaving,
  engraveRouteReadOnly,
  applyImageQualityPreset,
  materialLibrary,
  materialMode,
  materialSelectValue,
  handleMaterialSelectChange,
  handleThicknessSelectChange,
  handleReturnToLibrary,
  materialRefreshBusy,
  refreshMaterialLibrary,
  selectedOnly,
  setSelectedOnly,
  selectionKey,
  hasSceneImages = false,
  fillSettings,
  updateFillSettings,
  materialApplied,
  materialLayer,
  saveFillToMaterial,
  hasRec,
  recPowerPct,
  recFeedMpm,
  recPasses,
  recParamSource = null,
  customParams,
  setCustomParams,
  customPower,
  setCustomPower,
  customFeed,
  setCustomFeed,
  customPasses,
  setCustomPasses,
  maxWidthMm = 100,
  maxHeightMm = 100,
  workspaceLimits = null,
  onResetManualLimits = null,
  layersPanelOpen = false,
  onToggleLayersPanel = null,
  layersState = null,
  layersMembership = null,
  layerAssignButtons = null,
  layerRecs = {},
  airCapability = null,
  onAssignLayer = null,
  onUnassignSelected = null,
  onClearLayer = null,
  onUpdateLayerParam = null,
  onResetLayerParams = null,
}) {
  const limitW = Number(maxWidthMm) > 0 ? Number(maxWidthMm) : 100;
  const limitH = Number(maxHeightMm) > 0 ? Number(maxHeightMm) : 100;
  const limitsSourceText = workspaceLimits
    ? formatWorkspaceLimitsLabel(workspaceLimits)
    : (limitW === 100 && limitH === 100 ? "默认 100" : `固件 ${limitW}×${limitH}`);
  const limitsExceedWarning = workspaceLimits
    ? workspaceLimitsExceedsHardwareWarning(workspaceLimits)
    : "";
  const matchedMaterial =
    materialMode === "library" ? findMaterialOption(materialLibrary, form.material) : null;
  const isSurfaceOnly = Boolean(
    matchedMaterial && (matchedMaterial.thicknesses || []).length === 0 && matchedMaterial.surface,
  );
  const vectorStyles = availableDrawVectorStyles({ hasSceneImages, surfaceOnly: isSurfaceOnly });
  const effectiveVectorStyle = effectiveDrawVectorStyle(form.vector_style, {
    hasSceneImages,
    surfaceOnly: isSurfaceOnly,
  });
  const rasterImageMode = normalizeImageMode(form.image_mode);
  const rasterModeFields = imageModeFields(rasterImageMode);
  const hasAssignedLayers = Boolean(layersMembership?.hasAssignedLayers);
  const engraveLayerStyle = resolveEngraveLayerVectorStyle(form.vector_style);
  const engraveOnlyStyles = vectorStyles.filter((opt) => opt.value !== "cut");
  const showRasterControls = hasAssignedLayers
    ? (layersMembership?.counts?.image || 0) > 0
    : drawMode === "raster";
  return (
    <div className="m-draw-settings" id="draw-material-pane">
      {panel === "material" && <>
        <div className={`draw-material-top-grid${matchedMaterial && !isSurfaceOnly ? " has-thickness" : ""}`}>
          <div className="material-library-label">
            <span>材料库</span>
            <select
              className="select-input"
              aria-label="材料库"
              value={materialSelectValue}
              onChange={(event) => handleMaterialSelectChange(event.target.value)}
            >
              {materialLibrary.map((item) => (
                <option key={item.name} value={item.name}>
                  {item.name}
                </option>
              ))}
              <option value={CUSTOM_OPTION_VALUE}>{CUSTOM_OPTION_LABEL}</option>
            </select>
          </div>

          {matchedMaterial ? (() => {
            if (isSurfaceOnly) return null;
            const thicknesses = matchedMaterial.thicknesses || [];
            return (
              <label className="draw-thickness-field">
                厚度 mm
                <select
                  className="select-input"
                  value={form.thickness_mm}
                  onChange={(event) => handleThicknessSelectChange(event.target.value)}
                >
                  {thicknesses.length > 0 ? (
                    thicknesses.map((value) => (
                      <option key={String(value)} value={String(value)}>
                        {value}
                      </option>
                    ))
                  ) : (
                    <option value={String(form.thickness_mm || 3)}>
                      {`${form.thickness_mm || 3} mm`}
                    </option>
                  )}
                </select>
              </label>
            );
          })() : null}

          <button
            type="button"
            className="btn btn-ghost ghost-button icon-button draw-material-refresh-btn"
            title="刷新材料库"
            aria-label="刷新材料库"
            disabled={materialRefreshBusy}
            onClick={refreshMaterialLibrary}
          >
            <RefreshCw size={15} />
          </button>
        </div>

        {materialMode === "custom" ? (
          <div className="dimension-grid">
            <label>
              材料名称
              <input
                className="text-input"
                value={form.material}
                onChange={(event) => updateForm("material", event.target.value)}
              />
            </label>
            <label>
              厚度 mm
              <input
                className="text-input"
                type="number"
                min="0"
                step="0.1"
                value={form.thickness_mm}
                onChange={(event) => updateForm("thickness_mm", event.target.value)}
              />
            </label>
          </div>
        ) : !matchedMaterial ? (
          <label>
            厚度 mm
            <input
              className="text-input"
              type="number"
              min="0"
              step="0.1"
              value={form.thickness_mm}
              onChange={(event) => updateForm("thickness_mm", event.target.value)}
            />
          </label>
        ) : null}

        {materialMode === "custom" && materialLibrary.length > 0 ? (
          <button type="button" className="btn btn-ghost ghost-button" onClick={handleReturnToLibrary}>
            返回材料库
          </button>
        ) : null}

        {isSurfaceOnly && <p>表面通用材料只支持雕刻，不能切割。</p>}
        {isReadOnlyReferenceClient() && <p>材料库只读，可在电脑主窗口保存材料。</p>}
      </>}
      {panel === "size" && <>
      <div className="dimension-grid">
        <label>
          宽 mm
          <input
            className="text-input"
            id="draw-width-mm"
            type="number"
            min="0"
            max={limitW}
            step="0.1"
            value={form.width_mm}
            onChange={(event) => updateForm("width_mm", event.target.value)}
            placeholder={`自动 (≤${limitW})`}
          />
        </label>
        <label>
          高 mm
          <input
            className="text-input"
            id="draw-height-mm"
            type="number"
            min="0"
            max={limitH}
            step="0.1"
            value={form.height_mm}
            onChange={(event) => updateForm("height_mm", event.target.value)}
            placeholder={`自动 (≤${limitH})`}
          />
        </label>
      </div>
      <div className="wb-params-hint" id="draw-size-hint">
        宽、高都留空时：导入的 SVG / DXF 按原尺寸 1:1 输出（超出机器行程自动等比缩小）；填了宽或高就按填的尺寸等比放进去。
      </div>
      <div className="wb-params-hint" id="draw-workspace-limits-meta" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px", flexWrap: "wrap" }}>
        <span>当前机器行程：{limitsSourceText} mm</span>
        {workspaceLimits?.has_manual && onResetManualLimits ? (
          <button
            type="button"
            id="draw-restore-hardware-limits"
            className="btn btn-ghost ghost-button"
            onClick={onResetManualLimits}
          >
            恢复为固件值
          </button>
        ) : null}
      </div>
      {limitsExceedWarning ? (
        <div className="wb-params-hint" id="draw-limits-exceed-warning" role="alert" style={{ color: "var(--ob-amber, #f59e0b)" }}>
          {limitsExceedWarning}
        </div>
      ) : null}

      <label>开刻前，激光头对准
        <select id="draw-origin" value={form.origin} onChange={(event) => updateForm("origin", event.target.value)}>
          <option value="center">图案正中间</option>
          <option value="lower_left">图案左下角</option>
        </select>
      </label>
      </>}
      {panel === "craft" && <>
      <p>白色不刻。填充时，盖住的部分留白。手绘、直线和箭头只刻一笔。</p>
      <DrawLayersPanel
        open={layersPanelOpen}
        onToggleOpen={onToggleLayersPanel}
        layersState={layersState}
        membership={layersMembership}
        assignButtons={layerAssignButtons}
        layerRecs={layerRecs}
        airCapability={airCapability}
        engraveVectorStyle={engraveLayerStyle}
        surfaceOnlyMaterial={isSurfaceOnly}
        onAssignLayer={onAssignLayer}
        onUnassignSelected={onUnassignSelected}
        onClearLayer={onClearLayer}
        onUpdateLayerParam={onUpdateLayerParam}
        onResetLayerParams={onResetLayerParams}
      />

      {!hasAssignedLayers ? (
        <>
          <EngraveRouteSwitch
            idPrefix="draw"
            route={engraveRoute}
            onChange={setEngraveRoute}
            saving={engraveRouteSaving}
            readOnly={engraveRouteReadOnly}
          />

          {/* 刻法（r46）：按雕刻路线只列能用的——矢量：轮廓 / 填充；转图片：轮廓（描深色边缘）/ 填充（逐行扫描） */}
          {drawMode === "vector" ? (
            hasSceneImages ? (
              <>
                <div className="wb-params-hint" id="draw-vector-image-note">
                  画布含有插入的图片，生成时将自动按光栅整幅扫描。
                </div>
                <FillOptionsPanel idPrefix="draw-scan" settings={fillSettings} onChange={updateFillSettings} scanOnly />
              </>
            ) : (
              <>
                <label title="只影响闭合图形（矩形、菱形、椭圆、首尾相接的线）与文字；手绘、直线和箭头始终刻一笔。填充时，白色不刻，盖住的部分留白">
                  刻法
                  <select
                    className="select-input"
                    id="draw-vector-style"
                    value={effectiveVectorStyle}
                    onChange={(event) => updateForm("vector_style", event.target.value)}
                  >
                    {vectorStyles.map((opt) => (
                      <option key={opt.value} value={opt.value}>{{ outline: "只描边", fill: "涂满", cut: "切下来" }[opt.value] || opt.label}</option>
                    ))}
                  </select>
                </label>
                <label
                  className="checkbox-row draw-label"
                  title="只刻画布上选中的图形，位置保持在整幅画里的位置（补刻、重刻某一部分时能对上）"
                >
                  <input
                    type="checkbox"
                    id="draw-selected-only"
                    checked={selectedOnly}
                    onChange={(event) => setSelectedOnly(event.target.checked)}
                  />
                  只刻选中的图形（位置与整幅一致）
                  {selectedOnly ? `：已选 ${selectionKey ? selectionKey.split(",").length : 0} 个` : ""}
                </label>
                <FillOptionsPanel
                  idPrefix="draw"
                  settings={fillSettings}
                  onChange={updateFillSettings}
                  withFill={effectiveVectorStyle === "fill"}
                  withCut={effectiveVectorStyle === "cut"}
                  materialHint={
                    effectiveVectorStyle === "fill" || effectiveVectorStyle === "cut"
                      ? materialLayerHint(materialApplied, materialLayer?.label)
                      : ""
                  }
                  materialEntryLabel={materialLayer?.label || ""}
                  onSaveToMaterial={
                    !isReadOnlyReferenceClient() && materialLayer && (effectiveVectorStyle === "fill" || effectiveVectorStyle === "cut")
                      ? saveFillToMaterial
                      : null
                  }
                />
              </>
            )
          ) : (
            <label>
              刻法
              <select
                className="select-input"
                id="draw-image-strategy"
                value={normalizeDrawImageStrategy(form.image_strategy)}
                onChange={(event) => updateForm("image_strategy", event.target.value)}
              >
                {DRAW_IMAGE_STRATEGIES.map((opt) => (
                  <option key={opt.value} value={opt.value}>{opt.label}</option>
                ))}
              </select>
            </label>
          )}
        </>
      ) : (
        <>
          {(layersMembership?.counts?.engrave || 0) > 0 ? (
            <label title="设置矢量雕刻图层的闭合图形与文字刻法；切割由独立切割层按先内后外执行。填充时，白色不刻，盖住的部分留白">
              矢量雕刻层刻法
              <select
                className="select-input"
                id="draw-vector-style"
                value={engraveLayerStyle}
                onChange={(event) => updateForm("vector_style", event.target.value)}
              >
                {engraveOnlyStyles.map((opt) => (
                  <option key={opt.value} value={opt.value}>{{ outline: "只描边", fill: "涂满", cut: "切下来" }[opt.value] || opt.label}</option>
                ))}
              </select>
            </label>
          ) : null}
          {((layersMembership?.counts?.engrave || 0) > 0 || (layersMembership?.counts?.cut || 0) > 0) ? (
            <FillOptionsPanel
              idPrefix="draw"
              settings={fillSettings}
              onChange={updateFillSettings}
              withFill={(layersMembership?.counts?.engrave || 0) > 0 && engraveLayerStyle === "fill"}
              withCut={(layersMembership?.counts?.cut || 0) > 0}
              materialHint={
                (() => {
                  const hasVecFill = (layersMembership?.counts?.engrave || 0) > 0 && engraveLayerStyle === "fill";
                  const hasCut = (layersMembership?.counts?.cut || 0) > 0;
                  if (!hasVecFill && !hasCut) return "";
                  const shown = Array.isArray(materialApplied)
                    ? materialApplied.filter((k) => hasVecFill || CUT_MATERIAL_SETTING_KEYS.includes(k))
                    : [];
                  return materialLayerHint(shown, materialLayer?.label);
                })()
              }
            />
          ) : null}
        </>
      )}

      {showRasterControls ? (
        <>
          <QualityPresetBar
            id="draw-image-preset"
            value={detectImagePreset(rasterImageMode, form.line_interval_scale)}
            hints={IMAGE_PRESET_HINTS}
            onSelect={applyImageQualityPreset}
          />
          <div className="dimension-grid">
            <label>
              转换方式
              <select
                className="select-input"
                id="draw-image-mode"
                value={rasterImageMode}
                onChange={(event) => updateForm("image_mode", event.target.value)}
              >
                {IMAGE_MODE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>{{ outline: "只描边", fill: "涂满", cut: "切下来" }[opt.value] || opt.label}</option>
                ))}
              </select>
            </label>
            <label>
              行间距倍数
              <input
                className="text-input"
                id="draw-image-interval-scale"
                type="number"
                min={IMAGE_INTERVAL_SCALE_LIMITS.min}
                max={IMAGE_INTERVAL_SCALE_LIMITS.max}
                step="0.1"
                value={form.line_interval_scale}
                onChange={(event) => updateForm("line_interval_scale", event.target.value)}
              />
            </label>
          </div>
          {rasterModeFields.halftone ? (
            <div className="dimension-grid">
              <label>
                网点网格 mm
                <input
                  className="text-input"
                  id="draw-image-halftone-cell"
                  type="number"
                  min="0.2"
                  max="5"
                  step="0.1"
                  value={form.halftone_cell_mm}
                  onChange={(event) => updateForm("halftone_cell_mm", event.target.value)}
                />
              </label>
              <label>
                网点角度 °
                <input
                  className="text-input"
                  id="draw-image-halftone-angle"
                  type="number"
                  min="0"
                  max="90"
                  step="1"
                  value={form.halftone_angle_deg}
                  onChange={(event) => updateForm("halftone_angle_deg", event.target.value)}
                />
              </label>
            </div>
          ) : null}
          {rasterModeFields.grayscale ? (
            <label>
              灰度最小功率 %
              <input
                className="text-input"
                id="draw-image-gray-min"
                type="number"
                min="0"
                max="100"
                step="1"
                value={form.gray_min_power_percent}
                onChange={(event) => updateForm("gray_min_power_percent", event.target.value)}
              />
            </label>
          ) : null}
          {(!hasAssignedLayers || !fillPanelShowsScan(fillSettings, (layersMembership?.counts?.engrave || 0) > 0 && engraveLayerStyle === "fill")) ? (
            <FillOptionsPanel
              idPrefix="draw-scan"
              settings={fillSettings}
              onChange={updateFillSettings}
              scanOnly
              materialHint={
                hasAssignedLayers && Array.isArray(materialApplied)
                  ? materialLayerHint(
                      materialApplied.filter((k) => SCAN_MATERIAL_SETTING_KEYS.includes(k)),
                      materialLayer?.label,
                    )
                  : ""
              }
            />
          ) : null}
        </>
      ) : null}

      {!hasAssignedLayers && drawMode === "outline" ? (
        <label>
          轮廓平滑度（0.25 精细 ～ 8 简化）
          <input
            className="text-input"
            type="number"
            min="0.25"
            max="8"
            step="0.05"
            value={form.vector_simplify_factor}
            onChange={(event) => updateForm("vector_simplify_factor", event.target.value)}
            placeholder="默认 3"
          />
        </label>
      ) : null}

      {!hasAssignedLayers ? (
      <div className="wb-params" id="draw-params">
        <label className="wb-params-switch checkbox-row draw-label">
          <input
            type="checkbox"
            id="draw-custom-params"
            checked={customParams}
            onChange={(event) => {
              const on = event.target.checked;
              setCustomParams(on);
              if (on) {
                setCustomPower(String(recPowerPct));
                setCustomFeed(String(recFeedMpm));
                setCustomPasses(String(Math.max(1, Math.min(MANUAL_LIMITS.passes.max, recPasses))));
              }
            }}
          />
          <span>这次自定义功率和速度</span>
        </label>
        {customParams ? (
          <>
            <div className="wb-params-grid">
              <label>
                <span>功率 %</span>
                <input
                  className="text-input"
                  id="draw-custom-power"
                  type="number"
                  inputMode="decimal"
                  min={MANUAL_LIMITS.power.min}
                  max={MANUAL_LIMITS.power.max}
                  value={customPower}
                  onChange={(e) => setCustomPower(e.target.value)}
                />
              </label>
              <label>
                <span>速度 mm/min</span>
                <input
                  className="text-input"
                  id="draw-custom-feed"
                  type="number"
                  inputMode="numeric"
                  step="10"
                  min={MANUAL_LIMITS.feed.min}
                  max={MANUAL_LIMITS.feed.max}
                  value={customFeed}
                  onChange={(e) => setCustomFeed(e.target.value)}
                />
              </label>
              <label>
                <span>遍数</span>
                <input
                  className="text-input"
                  id="draw-custom-passes"
                  type="number"
                  inputMode="numeric"
                  min={MANUAL_LIMITS.passes.min}
                  max={MANUAL_LIMITS.passes.max}
                  value={customPasses}
                  onChange={(e) => setCustomPasses(e.target.value)}
                />
              </label>
            </div>
            <div className="wb-params-hint">只影响这次预览，不写回材料库。</div>
          </>
        ) : hasRec ? (
          <div className="wb-params-hint wb-params-rec-row" id="draw-params-recommended">
            <span>
              推荐参数：功率 {recPowerPct}% · 速度 {recFeedMpm} mm/min · {recPasses} 遍
            </span>
            <span
              id="draw-params-source"
              className={`ob-pill wb-param-source-pill ${recParamSource?.kind === "machine" ? "ob-pill--ok" : "ob-pill--off"}`}
              title={recParamSource?.machine_name ? `来源机器：${recParamSource.machine_name}` : undefined}
            >
              {formatParamSourceLabel(recParamSource)}
            </span>
          </div>
        ) : (
          <div className="wb-params-hint" id="draw-params-recommended">
            材料库推荐：暂无匹配参数（可勾选自定义，或前往材料实验室补充）
          </div>
        )}
      </div>
      ) : null}

      </>}
    </div>
  );
}
