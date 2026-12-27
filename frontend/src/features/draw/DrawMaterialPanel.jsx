import React from "react";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { CUSTOM_OPTION_VALUE, findMaterialOption } from "../../shared/materials/materialSelectState.js";
import { materialLook } from "../../materials/materialLook.js";
import { Field, Group, Row, Swatch } from "../../ui/index.js";

/** 刻在什么上：材料库逐项列出厚度，点一下就选好；库里没有的自己填名字和厚度。 */
export function DrawMaterialPanel({
  form, updateForm, materialLibrary, materialMode, materialRefreshBusy, refreshMaterialLibrary,
  handleMaterialSelectChange, handleThicknessSelectChange, handleReturnToLibrary, onDone,
}) {
  const custom = materialMode === "custom";
  const matched = custom ? null : findMaterialOption(materialLibrary, form.material);
  const pick = (name, thickness) => () => {
    handleMaterialSelectChange(name);
    if (thickness) handleThicknessSelectChange(thickness);
    onDone?.();
  };
  const thicknessField = (
    <Field id="draw-thickness" type="number" label="厚度" unit="mm" min={0} step={0.1} value={String(form.thickness_mm ?? "")}
      onChange={(value) => updateForm("thickness_mm", value)} />
  );
  if (custom) {
    return <>
      <Group note={isReadOnlyReferenceClient() ? "手机上改的只用这一次，要存进材料库请在电脑上操作。" : "只用这一次，不会存进材料库。"}>
        <div className="m-make-inline-grid">
          <Field id="draw-material-name" label="材料名字" value={form.material} onChange={(value) => updateForm("material", value)} />
          {thicknessField}
        </div>
      </Group>
      {materialLibrary.length > 0 && <Group>
        <Row title="从材料库里选" chevron onClick={handleReturnToLibrary} />
      </Group>}
    </>;
  }
  return <>
    {!matched && <Group note={`材料库里没有“${form.material}”，请选一种，或填好厚度。`}>
      <div className="m-make-inline-grid">{thicknessField}</div>
    </Group>}
    <Group id="draw-material-list" note={isReadOnlyReferenceClient() ? "手机上只能选，不能改材料库。" : null}>
      {materialLibrary.flatMap((item) => {
        const swatch = <Swatch image={materialLook(item.name).swatch} />;
        const chosen = item.name === matched?.name;
        const thicknesses = item.thicknesses || [];
        if (!thicknesses.length) {
          return [<Row key={item.name} swatch={swatch} title={item.name} subtitle="只刻表面，不能切"
            aria-pressed={chosen} selected={chosen} onClick={pick(item.name)} />];
        }
        return thicknesses.map((value) => {
          const selected = chosen && String(form.thickness_mm) === String(value);
          return <Row key={`${item.name}|${value}`} swatch={swatch} title={item.name} subtitle={`厚度 ${value} mm`}
            aria-pressed={selected} selected={selected} onClick={pick(item.name, String(value))} />;
        });
      })}
    </Group>
    <Group>
      <Row id="draw-material-custom" title="材料库里没有" subtitle="自己填名字和厚度" chevron
        onClick={() => handleMaterialSelectChange(CUSTOM_OPTION_VALUE)} />
      <Row title="重新读一遍材料库" disabled={materialRefreshBusy} onClick={refreshMaterialLibrary} />
    </Group>
  </>;
}
