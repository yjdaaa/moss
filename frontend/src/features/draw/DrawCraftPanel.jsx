import React from "react";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { FillFields } from "../../shared/engrave/components/FillFields.jsx";
import { DrawLayersPanel } from "./DrawLayersPanel.jsx";
import { availableDrawVectorStyles, effectiveDrawVectorStyle, normalizeDrawImageStrategy } from "../../shared/engrave/drawConnection.js";
import {
  CUT_MATERIAL_SETTING_KEYS,
  SCAN_MATERIAL_SETTING_KEYS,
  fillPanelShowsScan,
  resolveEngraveLayerVectorStyle,
} from "./drawLayers.js";
import { fillSettingsSummary, materialLayerHint } from "../../shared/materials/fillOptions.js";
import { formatParamSourceLabel } from "../../shared/materials/machineMaterials.js";
import { findMaterialOption } from "../../shared/materials/materialSelectState.js";
import { CUSTOM_PRESET, QUALITY_PRESET_OPTIONS, applyFillPreset, detectFillPreset, detectImagePreset } from "../../shared/materials/qualityPresets.js";
import { Button, CardBlock, Disclosure, Field, Group, Row, Segmented, Switch } from "../../ui/index.js";
import {
  IMAGE_INTERVAL_SCALE_LIMITS,
  IMAGE_MODE_OPTIONS,
  MANUAL_LIMITS,
  imageModeFields,
  normalizeImageMode,
} from "../../shared/engrave/workbenchParams.js";
import { PickRow } from "../../shared/engrave/components/PickRow.jsx";

const STYLE_LABELS = { outline: "只描边", fill: "填满", cut: "切下来" };

function PresetRow({ id, value, onChange }) {
  return <Row title="精细程度" subtitle={value === CUSTOM_PRESET ? "下面的细项改过，和三档都不同" : null} trailing={
    <Segmented size="sm" id={id} label="精细程度" value={value} onChange={onChange} options={QUALITY_PRESET_OPTIONS} />
  } />;
}

/** 怎么刻：先看到刻法和功率速度；分层、转图片和走刀细项收在下面，点开再看。 */
export function DrawCraftPanel({
  form, updateForm, drawMode, engraveRoute, setEngraveRoute, engraveRouteSaving, engraveRouteReadOnly,
  applyImageQualityPreset, materialLibrary, materialMode, selectedOnly, setSelectedOnly, selectionKey, hasSceneImages = false,
  fillSettings, updateFillSettings, materialApplied, materialLayer, saveFillToMaterial,
  hasRec, recPowerPct, recFeedMpm, recPasses, recParamSource = null,
  customParams, setCustomParams, customPower, setCustomPower, customFeed, setCustomFeed, customPasses, setCustomPasses,
  layersPanelOpen = false, onToggleLayersPanel = null, layersState = null, layersMembership = null, layerAssignButtons = null,
  layerRecs = {}, airCapability = null, onAssignLayer, onUnassignSelected, onClearLayer, onUpdateLayerParam, onResetLayerParams,
  previewDetail = "",
}) {
  const matched = materialMode === "library" ? findMaterialOption(materialLibrary, form.material) : null;
  const surfaceOnly = Boolean(matched && (matched.thicknesses || []).length === 0 && matched.surface);
  const counts = layersMembership?.counts || {};
  const layered = Boolean(layersMembership?.hasAssignedLayers);
  const layerStyle = resolveEngraveLayerVectorStyle(form.vector_style);
  const style = effectiveDrawVectorStyle(form.vector_style, { hasSceneImages, surfaceOnly });
  const vector = !layered && drawMode === "vector";
  const plainVector = vector && !hasSceneImages;

  const withFill = layered ? counts.engrave > 0 && layerStyle === "fill" : plainVector && style === "fill";
  const withCut = layered ? counts.cut > 0 : plainVector && style === "cut";
  const showPaths = layered ? counts.engrave > 0 || counts.cut > 0 : plainVector;
  const showRaster = layered ? counts.image > 0 : drawMode === "raster";
  // 填充设置里已含扫描项时，图片那份不重复显示
  const showScan = (showRaster && !(layered && fillPanelShowsScan(fillSettings, withFill))) || (vector && hasSceneImages);

  const applied = Array.isArray(materialApplied) ? materialApplied : [];
  const hintKeys = !layered || withFill ? applied : applied.filter((key) => CUT_MATERIAL_SETTING_KEYS.includes(key));
  const materialHint = withFill || withCut ? materialLayerHint(hintKeys, materialLayer?.label) : "";
  const scanHint = layered ? materialLayerHint(applied.filter((key) => SCAN_MATERIAL_SETTING_KEYS.includes(key)), materialLayer?.label) : "";
  const canSave = !layered && !isReadOnlyReferenceClient() && Boolean(materialLayer) && (withFill || withCut);

  const imageMode = normalizeImageMode(form.image_mode);
  const imageFields = imageModeFields(imageMode);
  const number = (key, label, props) => (
    <Field type="number" label={label} value={form[key]} onChange={(value) => updateForm(key, value)} {...props} />
  );
  const styleOptions = availableDrawVectorStyles({ hasSceneImages, surfaceOnly })
    .filter((opt) => !layered || opt.value !== "cut")
    .map(({ value }) => ({ value, label: STYLE_LABELS[value] }));
  const toggleCustom = (on) => {
    setCustomParams(on);
    if (!on) return;
    setCustomPower(String(recPowerPct));
    setCustomFeed(String(recFeedMpm));
    setCustomPasses(String(Math.max(1, Math.min(MANUAL_LIMITS.passes.max, recPasses))));
  };

  return <>
    {(!layered || counts.engrave > 0) && <Group note="白色不刻。填满时，盖住的部分留白。手绘、直线和箭头只刻一笔。">
      {layered ? <Row title="线条雕刻层" trailing={
        <Segmented id="draw-vector-style" size="sm" label="线条雕刻层怎么刻" value={layerStyle}
          onChange={(value) => updateForm("vector_style", value)} options={styleOptions} />
      } /> : plainVector ? <CardBlock>
        <Segmented id="draw-vector-style" label="刻法" value={style}
          onChange={(value) => updateForm("vector_style", value)} options={styleOptions} />
      </CardBlock> : vector ? <Row id="draw-vector-image-note" title="逐行刻整幅图" subtitle="画布里有图片，所有内容会合成一张图来刻" />
        : <CardBlock>
          <Segmented id="draw-image-strategy" label="刻法" value={normalizeDrawImageStrategy(form.image_strategy)}
            onChange={(value) => updateForm("image_strategy", value)}
            options={[{ value: "outline", label: STYLE_LABELS.outline }, { value: "raster", label: STYLE_LABELS.fill }]} />
        </CardBlock>}
      {!layered && <Row title="这次自定义功率和速度" subtitle={
        customParams ? "只用这一次，不改材料库" : <span id="draw-params-recommended">{hasRec ? <>
          <span id="draw-params-source"
            title={recParamSource?.machine_name ? `来自：${recParamSource.machine_name}` : undefined}>{formatParamSourceLabel(recParamSource)}</span>：{recPowerPct}% · {recFeedMpm} mm/min · {recPasses} 遍
        </> : "这种材料还没有推荐值，请打开后自己填"}</span>
      } trailing={<Switch id="draw-custom-params" label="这次自定义功率和速度" checked={customParams} onChange={toggleCustom} />} />}
      {!layered && customParams && <div className="m-draw-grid3">
        <Field id="draw-custom-power" type="number" inputMode="decimal" label="功率" unit="%" value={customPower} onChange={setCustomPower} {...MANUAL_LIMITS.power} />
        <Field id="draw-custom-feed" type="number" inputMode="numeric" label="速度" unit="mm/min" step={10} value={customFeed} onChange={setCustomFeed} {...MANUAL_LIMITS.feed} />
        <Field id="draw-custom-passes" type="number" inputMode="numeric" label="刻几遍" value={customPasses} onChange={setCustomPasses} {...MANUAL_LIMITS.passes} />
      </div>}
    </Group>}

    <Group>
      <DrawLayersPanel open={layersPanelOpen} onToggleOpen={onToggleLayersPanel} layersState={layersState}
        membership={layersMembership} assignButtons={layerAssignButtons} layerRecs={layerRecs} airCapability={airCapability}
        engraveVectorStyle={layerStyle} surfaceOnlyMaterial={surfaceOnly} onAssignLayer={onAssignLayer}
        onUnassignSelected={onUnassignSelected} onClearLayer={onClearLayer} onUpdateLayerParam={onUpdateLayerParam}
        onResetLayerParams={onResetLayerParams} />

      {(showRaster || (!layered && drawMode === "outline")) && <Disclosure id="draw-image-options" title="图片怎么转" keepMounted
        summary={showRaster ? IMAGE_MODE_OPTIONS.find((opt) => opt.value === imageMode)?.label.replace(/（.*/, "") : "描出深色边缘"}>
        {showRaster ? <>
          <PresetRow id="draw-image-preset" value={detectImagePreset(imageMode, form.line_interval_scale)} onChange={applyImageQualityPreset} />
          <PickRow id="draw-image-mode" title="转换方式" value={imageMode} options={IMAGE_MODE_OPTIONS}
            onSelect={(value) => updateForm("image_mode", value)} />
          <div className="m-make-inline-grid">
            {number("line_interval_scale", "行间距倍数", { id: "draw-image-interval-scale", step: 0.1, ...IMAGE_INTERVAL_SCALE_LIMITS })}
            {imageFields.halftone && number("halftone_cell_mm", "网点大小", { id: "draw-image-halftone-cell", unit: "mm", min: 0.2, max: 5, step: 0.1 })}
            {imageFields.halftone && number("halftone_angle_deg", "网点角度", { id: "draw-image-halftone-angle", unit: "°", min: 0, max: 90, step: 1 })}
            {imageFields.grayscale && number("gray_min_power_percent", "最浅处的功率", { id: "draw-image-gray-min", unit: "%", min: 0, max: 100, step: 1 })}
          </div>
        </> : <div className="m-make-inline-grid">
          {number("vector_simplify_factor", "轮廓平滑度", { id: "draw-image-smooth", min: 0.25, max: 8, step: 0.05, placeholder: "3", hint: "0.25 最细，8 最简" })}
        </div>}
      </Disclosure>}

      <Disclosure id="draw-more-craft" title="更多设置" keepMounted summary={showPaths ? fillSettingsSummary(fillSettings, { withFill, withCut }) : null}>
        {!layered && <Row title="线条画法" subtitle={engraveRouteReadOnly ? "手机上只能看，请在电脑上改" : "沿线条走更细更准；改了，写字和小智也会跟着改"}
          trailing={<Segmented size="sm" id="draw-engrave-route" label="线条画法" value={engraveRoute} onChange={setEngraveRoute}
            disabled={engraveRouteReadOnly || engraveRouteSaving}
            options={[{ value: "vector", label: "沿线条走" }, { value: "image", label: "转成图片" }]} />} />}
        {plainVector && <Row title="只刻选中的图形" subtitle={selectedOnly
          ? `已选 ${selectionKey ? selectionKey.split(",").length : 0} 个，位置和整幅一致` : "补刻一部分时用，位置和整幅一致"}
        trailing={<Switch id="draw-selected-only" label="只刻选中的图形" checked={selectedOnly} onChange={setSelectedOnly} />} />}
        {withFill && <PresetRow id="draw-fill-preset" value={detectFillPreset(fillSettings)}
          onChange={(key) => updateFillSettings(applyFillPreset(fillSettings, key))} />}
        {(materialHint || canSave) && <Row id="draw-material-layer" title={materialHint || "这组设置还没存进材料库"}
          trailing={canSave ? <Button id="draw-material-save" size="sm" onClick={saveFillToMaterial}>保存到材料库</Button> : null} />}
        {showPaths && <FillFields idPrefix="draw" settings={fillSettings} onChange={updateFillSettings} withFill={withFill} withCut={withCut} />}
        {showScan && scanHint && <Row title={scanHint} />}
        {showScan && <FillFields idPrefix="draw-scan" settings={fillSettings} onChange={updateFillSettings} scanOnly />}
        {previewDetail && <p className="m-gnote" id="draw-preview-detail">这次预览：{previewDetail}</p>}
      </Disclosure>
    </Group>
  </>;
}
