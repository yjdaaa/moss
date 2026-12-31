import React, { useState } from "react";
import { Download, RotateCcw, Target } from "lucide-react";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { FillFields } from "../../shared/engrave/components/FillFields.jsx";
import RegistrationPanel from "../../shared/engrave/components/RegistrationPanel.jsx";
import {
  fillSettingsSummary,
  materialLayerHint,
  normalizeFillSettings,
  offsetTablePayload,
} from "../../shared/materials/fillOptions.js";
import {
  IMAGE_INTERVAL_SCALE_LIMITS,
  IMAGE_MIDTONE_LIMITS,
  IMAGE_MODE_OPTIONS,
  midtoneLabel,
  resolveImageMidtone,
} from "../../shared/engrave/workbenchParams.js";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  Range,
  Row,
  Segmented,
  Sheet,
  Switch,
  Tile,
} from "../../ui/index.js";

/**
 * 创作弹层「更多设置」二级面板：
 * 完整收纳 engrave.md §5.3 全部不常用但绝不能丢的设置（排线、纯文字整件切穿、雕刻路线、
 * 11 种图片转换、中间调与恢复机器实测、点宽/直通/行间距、填充/切割/扫描细项与保存到材料库、
 * 沿外轮廓走边框、联网 FluidNC 的 SD 卡脱机刻、两点对位、导出 G 码）。
 */
export function MakeMoreSheet({
  previewNotes = [],
  open,
  onClose,
  tool = "text",
  draft,
  workflow = null,
  connectionForm,
  connectionStatus = null,
  sdAvailable = false,
  canExportGcode = false,
  exporting = false,
  onExportGcode = null,
  onSaveFillToMaterial = null,
  onAdoptRegistered = null,
  onLog = null,
  disableRegistration = false,
}) {
  const [showRegistration, setShowRegistration] = useState(false);

  if (!open || !draft) return null;

  const {
    textStyleEffective,
    setTextStyle,
    textUsesFill,
    textIsCut,
    engraveRoute,
    setEngraveRoute,
    engraveRouteSaving,
    engraveRouteReadOnly,
    imageEngravingMode,
    imageMode,
    setImageMode,
    imageExtras,
    setImageExtra,
    midtoneTouched,
    handleChangeMidtone,
    handleResetMidtone,
    imageFields,
    imageHeightMm,
    setImageHeightMm,
    offlineSd,
    setOfflineSd,
    calibration,
    handleFillSettingsChange,
    assets,
  } = draft;

  const {
    fillSettings,
    materialLayer,
    materialApplied,
    maxWidthMm,
    maxHeightMm,
    canEditProfiles,
    motionPayload,
    framingShape,
    handleFramingShapeChange,
  } = calibration;

  const { surfaceOnlyMaterial, recommendedMidtoneGamma } = assets;
  const s = normalizeFillSettings(fillSettings);

  const isText = tool === "text";
  const isImage = tool === "image";
  const isOutlineImg = imageEngravingMode === "outline";
  const scanOnly = isImage || (isText && engraveRoute === "image");
  const readOnly = isReadOnlyReferenceClient();
  const matHint = materialLayerHint(materialApplied, materialLayer?.label);
  const activeModeLabel =
    IMAGE_MODE_OPTIONS.find((opt) => opt.value === imageMode)?.label?.replace(/（.*）$/, "") || "自动识别";

  const activeMachineMidtone = isOutlineImg ? null : recommendedMidtoneGamma;
  const midtoneState = resolveImageMidtone({
    midtoneGamma: imageExtras?.midtoneGamma,
    midtoneTouched,
    machineMidtoneGamma: activeMachineMidtone,
  });
  const midtoneText = midtoneLabel(imageExtras?.midtoneGamma, {
    midtoneTouched,
    machineMidtoneGamma: activeMachineMidtone,
  });

  const scanSummary = [
    s.bidirectional ? "双向" : "单向",
    s.overscanAuto ? "过扫描自动" : `过扫描 ${s.overscanMm || 0} mm`,
    ...(s.bidirectional
      ? offsetTablePayload(s.scanOffsetTable).value
        ? ["偏移按速度表"]
        : Number(s.scanOffsetMm)
          ? [`偏移 ${s.scanOffsetMm} mm`]
          : []
      : []),
  ].join(" · ");

  const fillSummaryText = scanOnly
    ? scanSummary
    : `${fillSettingsSummary(s, { withFill: textUsesFill, withCut: textIsCut })}${matHint ? " · 来自材料库" : ""}`;

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title="更多设置"
      size="sm"
      layer="sheet-2"
      closeLabel="完成"
      headerRight={null}
      data-testid="make-more-sheet"
    >
      {previewNotes.length > 0 && <Group label="当前预览" data-testid="make-more-notes">
        {previewNotes.map((note) => <Row key={note} title={note} />)}
      </Group>}
      {isText ? (
        <Group label="文字刻法与线条">
          <Row
            title="排线填充"
            subtitle={engraveRoute === "image" ? "转图片路线固定为实心扫描" : "线距更宽，刻得更快"}
            disabled={engraveRoute === "image"}
            trailing={
              <Switch
                label="排线填充"
                checked={textStyleEffective === "hatch"}
                disabled={engraveRoute === "image"}
                onChange={(on) => setTextStyle(on ? "hatch" : "outline")}
              />
            }
          />
          {!surfaceOnlyMaterial ? (
            <Row
              title="纯文字整件切穿"
              subtitle={engraveRoute === "image" ? "转图片路线固定为实心扫描" : "把每个字的外轮廓直接切穿（区别于切下外框）"}
              disabled={engraveRoute === "image"}
              trailing={
                <Switch
                  label="纯文字整件切穿"
                  checked={textStyleEffective === "cut"}
                  disabled={engraveRoute === "image"}
                  onChange={(on) => setTextStyle(on ? "cut" : "outline")}
                />
              }
            />
          ) : null}
          <Row
            title="线条画法"
            subtitle={engraveRouteReadOnly ? "手机只读，请在电脑上修改" : "沿线条走更细更准，与画板和小智共用"}
            trailing={
              <Segmented
                size="sm"
                label="线条画法"
                disabled={engraveRouteReadOnly || engraveRouteSaving}
                value={engraveRoute}
                onChange={setEngraveRoute}
                options={[
                  { value: "vector", label: "沿线条走" },
                  { value: "image", label: "转成图片" },
                ]}
              />
            }
          />
        </Group>
      ) : null}

      {isImage ? (
        <Group label="图像转换与补偿">
          <Disclosure title="图像转换方式（11 种）" summary={activeModeLabel}>
            <div className="m-make-mode-grid" role="listbox" aria-label="图像转换方式">
              {IMAGE_MODE_OPTIONS.map((opt) => (
                <Row
                  key={opt.value}
                  role="option"
                  aria-selected={imageMode === opt.value}
                  title={opt.label}
                  selected={imageMode === opt.value}
                  onClick={() => setImageMode(opt.value)}
                />
              ))}
            </div>
          </Disclosure>

          {imageFields.halftone ? (
            <div className="m-make-inline-grid">
              <Field
                type="number"
                label="网点网格"
                unit="mm"
                placeholder="自动"
                value={imageExtras.halftoneCellMm}
                onChange={(val) => setImageExtra("halftoneCellMm", val)}
              />
              <Field
                type="number"
                label="网点角度"
                unit="°"
                placeholder="45"
                value={imageExtras.halftoneAngleDeg}
                onChange={(val) => setImageExtra("halftoneAngleDeg", val)}
              />
            </div>
          ) : null}

          {imageFields.grayscale ? (
            <CardBlock>
              <Field
                type="number"
                label="灰度最小功率"
                unit="%"
                placeholder="0"
                hint="最黑处用本次功率，最浅处用这里的最小功率；纯白不出光"
                value={imageExtras.grayMinPowerPercent}
                onChange={(val) => setImageExtra("grayMinPowerPercent", val)}
              />
            </CardBlock>
          ) : null}

          {!isOutlineImg ? (
            <CardBlock>
              <Range
                label="中间调"
                min={IMAGE_MIDTONE_LIMITS.min}
                max={IMAGE_MIDTONE_LIMITS.max}
                step={IMAGE_MIDTONE_LIMITS.step}
                value={Number.isFinite(midtoneState.sliderValue) ? midtoneState.sliderValue : 1}
                valueText={midtoneText}
                onChange={(val) => handleChangeMidtone(String(val))}
              />
              {midtoneTouched && activeMachineMidtone != null ? (
                <Button
                  size="sm"
                  variant="sec"
                  icon={<RotateCcw aria-hidden="true" />}
                  onClick={handleResetMidtone}
                >
                  恢复机器实测
                </Button>
              ) : null}
            </CardBlock>
          ) : null}

          <div className="m-make-inline-grid">
            <Field
              type="number"
              label="成品高度"
              unit="mm"
              placeholder={`自动 (≤${maxHeightMm})`}
              value={imageHeightMm}
              onChange={setImageHeightMm}
            />
            {!imageExtras.passThrough ? (
              <Field
                type="number"
                label="行间距倍数"
                placeholder="1"
                min={IMAGE_INTERVAL_SCALE_LIMITS.min}
                max={IMAGE_INTERVAL_SCALE_LIMITS.max}
                step={0.1}
                value={imageExtras.intervalScale}
                onChange={(val) => setImageExtra("intervalScale", val)}
              />
            ) : null}
            <Field
              type="number"
              label="点宽补偿"
              unit="mm"
              placeholder="不补偿"
              step={0.01}
              value={imageExtras.dotWidthMm}
              onChange={(val) => setImageExtra("dotWidthMm", val)}
            />
          </div>

          <Row
            title="直通（不重采样）"
            subtitle="按原图像素逐点雕刻，行间距由成品宽度推算"
            trailing={
              <Switch
                label="直通（不重采样）"
                checked={Boolean(imageExtras.passThrough)}
                onChange={(v) => setImageExtra("passThrough", v)}
              />
            }
          />
        </Group>
      ) : null}

      {isText || isImage ? (
        <Group>
          <Disclosure title={scanOnly ? "扫描参数" : "走刀与填充细项"} summary={fillSummaryText} keepMounted>
            {matHint || (!readOnly && materialLayer && !scanOnly && (textUsesFill || textIsCut) && onSaveFillToMaterial) ? (
              <Row
                title={matHint || `当前材料条目未存这组设置`}
                subtitle="扫描偏移与加速度跟机器走，不存材料库"
                trailing={
                  !readOnly && materialLayer && !scanOnly && (textUsesFill || textIsCut) && onSaveFillToMaterial ? (
                    <Button size="sm" variant="sec" onClick={onSaveFillToMaterial}>
                      保存到材料库
                    </Button>
                  ) : null
                }
              />
            ) : null}

            <FillFields
              settings={s}
              onChange={handleFillSettingsChange}
              withFill={textUsesFill}
              withCut={textIsCut}
              scanOnly={scanOnly}
            />
          </Disclosure>
        </Group>
      ) : null}

      <Group label="加工与导出">
        <Row
          title="走边框时贴着图案走"
          subtitle={!canEditProfiles ? "手机只读，请在电脑主窗口修改" : "沿图形外轮廓绕圈，而不是外接矩形"}
          disabled={!canEditProfiles}
          trailing={
            <Switch
              label="走边框时贴着图案走"
              checked={framingShape === "hull"}
              disabled={!canEditProfiles}
              onChange={(on) => handleFramingShapeChange(on ? "hull" : "box")}
            />
          }
        />
        {sdAvailable ? (
          <Row
            title="存到机器的 SD 卡里刻"
            subtitle="要先插卡，刻时可关电脑；不支持断点续雕与实时微调"
            trailing={
              <Switch
                label="存到机器的 SD 卡里刻"
                checked={Boolean(offlineSd)}
                onChange={setOfflineSd}
              />
            }
          />
        ) : null}
        {workflow?.workflow_id ? (
          <Row
            tile={<Tile tone="gray" icon={<Target />} />}
            title="对准两个标记点"
            subtitle="往印好的东西上补刻"
            chevron
            onClick={() => setShowRegistration((v) => !v)}
          />
        ) : null}
        {showRegistration && workflow?.workflow_id ? (
          <CardBlock>
            <RegistrationPanel
              workflow={workflow}
              connectionForm={connectionForm}
              connectionStatus={connectionStatus}
              machineMotion={motionPayload?.machine_motion}
              workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
              disabled={disableRegistration}
              onLog={onLog}
              onRegistered={(wf) => {
                onAdoptRegistered?.(wf, "对位预览");
                setShowRegistration(false);
              }}
            />
          </CardBlock>
        ) : null}
        <Row
          tile={<Tile tone="gray" icon={<Download />} />}
          title="导出 G 码文件"
          disabled={!canExportGcode || exporting}
          chevron
          onClick={() => void onExportGcode?.()}
        />
      </Group>
    </Sheet>
  );
}
