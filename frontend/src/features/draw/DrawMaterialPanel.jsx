import React, { useEffect, useState } from "react";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import { CUSTOM_OPTION_VALUE, findMaterialOption } from "../../shared/materials/materialSelectState.js";
import { materialLook } from "../../materials/materialLook.js";
import { Field, Group, Row, Swatch, Switch } from "../../ui/index.js";
import { MAX_BOARD_MM, MIN_BOARD_MM, formatBoardMm, validateBoardDimensionMm } from "./drawBoard.js";

function DrawBoardSizeGroup({ boardState }) {
  const { board, setBoardDimensions, setBoardLocked } = boardState;
  const [widthDraft, setWidthDraft] = useState(() => formatBoardMm(board.widthMm));
  const [heightDraft, setHeightDraft] = useState(() => formatBoardMm(board.heightMm));
  const [widthError, setWidthError] = useState("");
  const [heightError, setHeightError] = useState("");

  useEffect(() => {
    setWidthDraft((prev) => {
      const check = validateBoardDimensionMm(prev);
      return check.valid && check.value === board.widthMm ? prev : formatBoardMm(board.widthMm);
    });
    setWidthError("");
  }, [board.widthMm]);

  useEffect(() => {
    setHeightDraft((prev) => {
      const check = validateBoardDimensionMm(prev);
      return check.valid && check.value === board.heightMm ? prev : formatBoardMm(board.heightMm);
    });
    setHeightError("");
  }, [board.heightMm]);

  const handleDimensionChange = (axis, raw) => {
    const isWidth = axis === "width";
    const setDraft = isWidth ? setWidthDraft : setHeightDraft;
    const setError = isWidth ? setWidthError : setHeightError;
    setDraft(raw);
    const check = validateBoardDimensionMm(raw, isWidth ? "材料宽" : "材料高");
    if (check.empty) {
      setError("");
      return;
    }
    if (!check.valid) {
      setError(check.error);
      return;
    }
    setError("");
    setBoardDimensions(isWidth ? { widthMm: check.value } : { heightMm: check.value });
  };

  const handleBlur = (axis) => {
    const isWidth = axis === "width";
    const raw = isWidth ? widthDraft : heightDraft;
    const check = validateBoardDimensionMm(raw, isWidth ? "材料宽" : "材料高");
    if (check.empty) {
      if (isWidth) {
        setWidthDraft(formatBoardMm(board.widthMm));
        setWidthError("");
      } else {
        setHeightDraft(formatBoardMm(board.heightMm));
        setHeightError("");
      }
    }
  };

  return (
    <Group
      label="材料板大小"
      note="板子只用来对照摆放，不参与雕刻；实际刻在哪里由「大小和起点」里的起点决定。右下角把手滑出画面时，也可以直接在这里改宽和高。"
    >
      <div className="m-make-inline-grid" id="draw-board-size-fields">
        <Field
          id="draw-board-width-mm"
          type="number"
          label="宽"
          unit="mm"
          min={MIN_BOARD_MM}
          max={MAX_BOARD_MM}
          step={1}
          value={widthDraft}
          error={widthError || null}
          onChange={(value) => handleDimensionChange("width", value)}
          onBlur={() => handleBlur("width")}
        />
        <Field
          id="draw-board-height-mm"
          type="number"
          label="高"
          unit="mm"
          min={MIN_BOARD_MM}
          max={MAX_BOARD_MM}
          step={1}
          value={heightDraft}
          error={heightError || null}
          onChange={(value) => handleDimensionChange("height", value)}
          onBlur={() => handleBlur("height")}
        />
      </div>
      <Row
        title="锁住板子位置和大小"
        subtitle="锁住后不能拖动画布里的板子把手"
        trailing={
          <Switch
            id="draw-board-lock-switch"
            label="锁住板子位置和大小"
            checked={Boolean(board.locked)}
            onChange={(checked) => setBoardLocked(checked)}
          />
        }
      />
    </Group>
  );
}

/** 刻在什么上：上方可改材料板长宽与锁定，下方材料库逐项列出厚度，点一下就选好；库里没有的自己填名字和厚度。 */
export function DrawMaterialPanel({
  form, updateForm, materialLibrary, materialMode, materialRefreshBusy, refreshMaterialLibrary,
  handleMaterialSelectChange, handleThicknessSelectChange, handleReturnToLibrary, onDone, boardState = null,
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
  const boardSection = boardState ? <DrawBoardSizeGroup boardState={boardState} /> : null;
  if (custom) {
    return <>
      {boardSection}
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
    {boardSection}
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
