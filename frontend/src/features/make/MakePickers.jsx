import React from "react";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { formatParamSourceLabel } from "../../shared/materials/machineMaterials.js";
import { materialLook } from "../../materials/materialLook.js";
import { pickThicknessForMaterial } from "../../shared/materials/materialSelectState.js";
import { MANUAL_LIMITS, TEXT_BORDER_OPTIONS } from "../../shared/engrave/workbenchParams.js";
import { Field, Picker, Range, Row, Stepper, Swatch, Switch } from "../../ui/index.js";

/** 材料与厚度挑选小窗：使用 materialLook 真实材质小样。 */
export function MaterialPicker({
  open,
  onClose,
  anchorRef,
  materials = [],
  selectedMaterial,
  selectedThickness,
  onSelectMaterial,
  onOpenAddMaterial = null,
}) {
  const readOnly = isReadOnlyReferenceClient();
  const rows = [];
  for (const mat of materials) {
    const look = materialLook(mat.name);
    const thicknesses = Array.isArray(mat.thicknesses) ? mat.thicknesses.filter((t) => Number(t) > 0) : [];
    if (thicknesses.length === 0 && mat.surface) {
      const selected = selectedMaterial === mat.name;
      rows.push({
        key: `${mat.name}|surface`,
        name: mat.name,
        thickness: pickThicknessForMaterial(mat, selectedThickness),
        subtitle: "表面",
        swatch: look.swatch,
        selected,
      });
    } else {
      for (const th of thicknesses) {
        const thStr = String(th);
        const selected = selectedMaterial === mat.name && String(selectedThickness) === thStr;
        rows.push({
          key: `${mat.name}|${thStr}`,
          name: mat.name,
          thickness: thStr,
          subtitle: `厚度 ${thStr} mm`,
          swatch: look.swatch,
          selected,
        });
      }
    }
  }

  return (
    <Picker
      open={open}
      onClose={onClose}
      anchorRef={anchorRef}
      title="选择材料"
      data-testid="make-picker-material"
    >
      <div role="listbox" aria-label="选择材料">
        {rows.map((item) => (
          <Row
            key={item.key}
            role="option"
            aria-selected={item.selected}
            swatch={<Swatch image={item.swatch} />}
            title={item.name}
            subtitle={item.subtitle}
            selected={item.selected}
            onClick={() => {
              onSelectMaterial?.(item.name, item.thickness);
              onClose?.("select");
            }}
          />
        ))}
        {!readOnly && onOpenAddMaterial ? (
          <Row
            title="添加新材料"
            subtitle="在材料库中新建或试刻"
            chevron
            onClick={() => {
              onClose?.("action");
              onOpenAddMaterial();
            }}
          />
        ) : null}
      </div>
    </Picker>
  );
}

/** 功率和速度小窗：自动按材料推荐，或自定义（范围严格对齐后端 1~100%、100~6000 mm/min、1~5 遍）。 */
export function PowerSpeedPicker({
  open,
  onClose,
  anchorRef,
  paramSource = null,
  powerPercent = 42,
  recommendedFeedRate = 1800,
  recommendedPasses = 1,
  customParams = false,
  setCustomParams,
  customPower,
  setCustomPower,
  customFeed,
  setCustomFeed,
  customPasses,
  setCustomPasses,
}) {
  const sourceLabel = formatParamSourceLabel(paramSource);
  const powerNum = Math.min(MANUAL_LIMITS.power.max, Math.max(MANUAL_LIMITS.power.min, Number(customPower) || Math.round(powerPercent) || 42));
  const feedNum = Math.min(MANUAL_LIMITS.feed.max, Math.max(MANUAL_LIMITS.feed.min, Number(customFeed) || Math.round(recommendedFeedRate) || 1800));
  const passesNum = Math.min(MANUAL_LIMITS.passes.max, Math.max(MANUAL_LIMITS.passes.min, Math.round(Number(customPasses) || recommendedPasses || 1)));

  const handleToggleAuto = (autoOn) => {
    const customOn = !autoOn;
    setCustomParams(customOn);
    if (customOn) {
      setCustomPower(String(Math.round(powerPercent)));
      setCustomFeed(String(Math.round(recommendedFeedRate)));
      setCustomPasses(String(Math.max(1, Math.min(MANUAL_LIMITS.passes.max, Math.round(recommendedPasses || 1)))));
    }
  };

  return (
    <Picker
      open={open}
      onClose={onClose}
      anchorRef={anchorRef}
      title="功率和速度"
      data-testid="make-picker-power"
    >
      <Row
        title="按材料自动"
        subtitle={`${sourceLabel}，一般不用改`}
        trailing={<Switch label="按材料自动" checked={!customParams} onChange={handleToggleAuto} />}
      />
      {customParams ? (
        <div className="m-make-picker-block">
          <Range
            label="功率"
            min={MANUAL_LIMITS.power.min}
            max={MANUAL_LIMITS.power.max}
            step={1}
            value={powerNum}
            valueText={`${powerNum}%`}
            onChange={(val) => setCustomPower(String(val))}
          />
          <Range
            label="速度"
            min={MANUAL_LIMITS.feed.min}
            max={MANUAL_LIMITS.feed.max}
            step={50}
            value={feedNum}
            valueText={`${feedNum} mm/min`}
            onChange={(val) => setCustomFeed(String(val))}
          />
          <Row
            title="走几遍"
            trailing={
              <Stepper
                label="走几遍"
                min={MANUAL_LIMITS.passes.min}
                max={MANUAL_LIMITS.passes.max}
                step={1}
                unit="遍"
                value={passesNum}
                onChange={(val) => setCustomPasses(String(val))}
              />
            }
          />
          <p className="m-make-picker-note">只用于这一次生成，不会改材料库；速度 100–6000 mm/min，最多 5 遍。</p>
        </div>
      ) : (
        <p className="m-make-picker-note">
          当前使用{sourceLabel}：{Math.round(powerPercent)}% · {Math.round(recommendedFeedRate)} mm/min · {recommendedPasses} 遍。
        </p>
      )}
    </Picker>
  );
}

const BORDER_LABELS = {
  none: "不加",
  rect: "矩形",
  rounded: "圆角矩形",
  circle: "圆牌",
  ellipse: "椭圆",
};

/** 外框 / 铭牌小窗：支持矩形、圆角矩形、圆牌、椭圆、木牌尺寸、双线与切下外框。 */
export function BorderPicker({
  open,
  onClose,
  anchorRef,
  textBorder,
  setTextBorder,
  canCutBorder = true,
  dimensions = null,
  maxWidthMm = 200,
  maxHeightMm = 200,
}) {
  const border = textBorder || { shape: "none", double: false, cutBorder: false, boardWidthMm: "", boardHeightMm: "" };
  const hasBorder = Boolean(border.shape && border.shape !== "none");

  const selectShape = (shape) => {
    if (shape === "none") {
      setTextBorder({ ...border, shape: "none" });
      onClose?.("select");
      return;
    }
    const defaultW = Math.min(maxWidthMm, Math.max(40, Math.ceil((Number(dimensions?.width) || 36) + 24)));
    const defaultH = Math.min(maxHeightMm, Math.max(24, Math.ceil((Number(dimensions?.height) || 12) + 18)));
    const nextW = String(border.boardWidthMm || "").trim() ? border.boardWidthMm : String(shape === "circle" ? Math.max(defaultW, defaultH) : defaultW);
    const nextH = String(border.boardHeightMm || "").trim() ? border.boardHeightMm : String(defaultH);
    setTextBorder({ ...border, shape, boardWidthMm: nextW, boardHeightMm: nextH });
  };

  return (
    <Picker
      open={open}
      onClose={onClose}
      anchorRef={anchorRef}
      title="加个外框"
      data-testid="make-picker-border"
    >
      <div role="listbox" aria-label="外框形状">
        {TEXT_BORDER_OPTIONS.map((opt) => {
          const selected = (border.shape || "none") === opt.value;
          return (
            <Row
              key={opt.value}
              role="option"
              aria-selected={selected}
              title={BORDER_LABELS[opt.value] || opt.label}
              selected={selected}
              onClick={() => selectShape(opt.value)}
            />
          );
        })}
      </div>
      {hasBorder ? (
        <>
          <div className="m-make-inline-grid">
            <Field
              type="number"
              label={border.shape === "circle" ? "木牌直径" : "木牌宽"}
              unit="mm"
              value={border.boardWidthMm ?? ""}
              onChange={(val) => setTextBorder({ ...border, boardWidthMm: val })}
              min={1}
              max={maxWidthMm}
            />
            {border.shape !== "circle" ? (
              <Field
                type="number"
                label="木牌高"
                unit="mm"
                value={border.boardHeightMm ?? ""}
                onChange={(val) => setTextBorder({ ...border, boardHeightMm: val })}
                min={1}
                max={maxHeightMm}
              />
            ) : null}
          </div>
          <Row
            title="双线外框"
            trailing={
              <Switch
                label="双线外框"
                checked={Boolean(border.double)}
                onChange={(v) => setTextBorder({ ...border, double: v })}
              />
            }
          />
          {canCutBorder ? (
            <Row
              title="刻完沿外框切下来"
              subtitle="先雕内文，再按材料切割参数切穿最外圈"
              trailing={
                <Switch
                  label="刻完沿外框切下来"
                  checked={Boolean(border.cutBorder)}
                  onChange={(v) => setTextBorder({ ...border, cutBorder: v })}
                />
              }
            />
          ) : null}
        </>
      ) : null}
    </Picker>
  );
}

/** 起点挑选小窗（文字与照片共用；统一使用“正中间” / “左下角”）。 */
export function OriginPicker({
  open,
  onClose,
  anchorRef,
  origin,
  onSelectOrigin,
  readOnly = false,
}) {
  const options = [
    { value: "center", label: "正中间", subtitle: "激光头对准图案正中间" },
    { value: "lower_left", label: "左下角", subtitle: "激光头对准图案左下角" },
  ];
  return (
    <Picker
      open={open}
      onClose={onClose}
      anchorRef={anchorRef}
      title="从哪里开始"
      options={options}
      value={origin}
      onSelect={(val) => onSelectOrigin?.(val)}
      footer={readOnly ? <p className="m-make-picker-note">手机只读：改动仅本次生效，不修改电脑默认起点。</p> : null}
      data-testid="make-picker-origin"
    />
  );
}
