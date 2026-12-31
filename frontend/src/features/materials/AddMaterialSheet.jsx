import React, { useMemo, useState } from "react";
import { Grid3X3, Layers } from "lucide-react";
import { postJson } from "../../api/client.js";
import { materialLook } from "../../materials/materialLook.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  Row,
  Sheet,
  Stepper,
  Swatch,
  Switch,
  Tile,
  Warn,
} from "../../ui/index.js";
import {
  BORROWED_UNTESTED_MARKER,
  buildBorrowedMaterialPayload,
  formatThicknessSummary,
} from "./materialHelpers.js";
import { buildMaterialSavePayload, parseThicknessList } from "../../shared/materials/materialPayloads.js";

/**
 * 「添加一种材料」弹层（对标原型 addMat）：
 * - 只要填名字和厚度，功率不知道可以选“试刻一小块，自动挑”或“先借用相近材料的参数”；
 * - 借用参数由前端复制源材料参考值、标明“还没试过”，提交 `/api/material-lab/manage` 照样过材料安全校验；
 * - 折叠“更多”里保留手动填初始功率、速度和多个厚度的能力。
 */
export function AddMaterialSheet({
  open = false,
  onClose = null,
  materials = {},
  libraryReady = true,
  readOnly = false,
  onCreated = null,
  onStartTestBurn = null,
}) {
  const [name, setName] = useState("");
  const [thicknessMm, setThicknessMm] = useState(3);
  const [surfaceOnly, setSurfaceOnly] = useState(false);
  const [borrowPickerOpen, setBorrowPickerOpen] = useState(false);
  const [borrowSource, setBorrowSource] = useState("");
  const [manualPower, setManualPower] = useState(40);
  const [manualFeed, setManualFeed] = useState(1500);
  const [extraThicknesses, setExtraThicknesses] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const existingNames = useMemo(() => Object.keys(materials || {}), [materials]);
  const selectedSourceName = borrowSource && materials[borrowSource] ? borrowSource : existingNames[0] || "";

  const resetForm = () => {
    setName("");
    setThicknessMm(3);
    setSurfaceOnly(false);
    setBorrowPickerOpen(false);
    setBorrowSource("");
    setManualPower(40);
    setManualFeed(1500);
    setExtraThicknesses("");
    setBusy(false);
    setError("");
  };

  const handleClose = (reason) => {
    if (busy) return;
    resetForm();
    onClose?.(reason);
  };

  const submitPayload = async (payload, { openTestAfter = false } = {}) => {
    if (!libraryReady || readOnly) {
      setError("当前不可写入材料库");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const res = await postJson("/api/material-lab/manage", payload);
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        const savedName = payload.material;
        const savedThick = payload.surface ? "surface" : String(payload.thickness_mm ?? thicknessMm);
        resetForm();
        onCreated?.({ name: savedName, thickness: savedThick });
        onClose?.("saved");
        if (openTestAfter) {
          onStartTestBurn?.({ material: savedName, thickness: savedThick, purpose: "raster" });
        }
      } else {
        setError(res.data?.result || res.data?.detail || "添加材料失败（可能未通过材料安全校验）");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleCreateAndTest = () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setError("请先填写材料名字");
      return;
    }
    const basePayload = buildMaterialSavePayload({
      material: trimmed,
      thickList: surfaceOnly ? [] : [thicknessMm],
      surfaceOnly,
      power: 40,
      feedRate: 1500,
      laserMode: "engrave",
      engravingMode: "raster",
    });
    const thKey = surfaceOnly ? "surface" : String(thicknessMm);
    if (basePayload.thicknesses?.[thKey]?.engrave?.raster) {
      basePayload.thicknesses[thKey].engrave.raster.notes = `新建材料，${BORROWED_UNTESTED_MARKER}`;
    }
    basePayload.notes = `新建材料，${BORROWED_UNTESTED_MARKER}`;
    void submitPayload(basePayload, { openTestAfter: true });
  };

  const handleBorrowSave = () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setError("请先填写材料名字");
      return;
    }
    if (!selectedSourceName || !materials[selectedSourceName]) {
      setError("当前没有可借用的相近材料");
      return;
    }
    const built = buildBorrowedMaterialPayload({
      name: trimmed,
      thicknessMm,
      surfaceOnly,
      sourceMaterialName: selectedSourceName,
      sourceMaterialObj: materials[selectedSourceName],
    });
    if (built.error) {
      setError(built.error);
      return;
    }
    void submitPayload(built.payload);
  };

  const handleManualSave = () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setError("请先填写材料名字");
      return;
    }
    const p = Number(manualPower);
    const f = Number(manualFeed);
    if (!Number.isFinite(p) || p <= 0 || p > 100) {
      setError("功率须在 1 ~ 100% 之间");
      return;
    }
    if (!Number.isFinite(f) || f < 60 || f > 36000) {
      setError("速度须在 60 ~ 36000 mm/min 之间");
      return;
    }
    const extraList = extraThicknesses.trim() ? parseThicknessList(extraThicknesses) : [];
    const thickList = surfaceOnly ? [] : [...new Set([thicknessMm, ...extraList])];
    if (!surfaceOnly && thickList.length === 0) {
      setError("请至少填写一个有效厚度");
      return;
    }
    const payload = buildMaterialSavePayload({
      material: trimmed,
      thickList,
      surfaceOnly,
      power: p,
      feedRate: f,
      laserMode: "engrave",
      engravingMode: "raster",
    });
    void submitPayload(payload);
  };

  return (
    <Sheet
      open={open}
      onClose={handleClose}
      title="添加一种材料"
      size="sm"
      canClose={!busy}
      headerLeft={null}
      data-testid="add-material-sheet"
    >
      <div className="m-mat-stack">
        {error ? (
          <Warn tone="error" data-testid="add-material-error">
            {error}
          </Warn>
        ) : null}

        <Group>
          <CardBlock>
            <Field
              label="材料名字"
              value={name}
              onChange={(val) => {
                setName(val);
                if (error) setError("");
              }}
              placeholder="比如松木、胡桃木、皮革"
              disabled={busy}
              data-testid="add-material-name"
            />
          </CardBlock>
          <Row
            title="不分厚度（只刻表面）"
            subtitle="适合阳极氧化铝、涂层金属等只刻表面的材料"
            trailing={
              <Switch
                label="不分厚度（只刻表面）"
                checked={surfaceOnly}
                onChange={setSurfaceOnly}
                disabled={busy}
              />
            }
          />
          {!surfaceOnly ? (
            <Row
              title="厚度"
              trailing={
                <Stepper
                  label="材料厚度"
                  value={thicknessMm}
                  onChange={setThicknessMm}
                  min={0.1}
                  max={30}
                  step={0.5}
                  unit="mm"
                  disabled={busy}
                  data-testid="add-material-thickness"
                />
              }
            />
          ) : null}
        </Group>

        <Group label="功率怎么定">
          <Row
            tile={<Tile tone="gray" icon={<Grid3X3 />} />}
            title="试刻一小块，自动挑"
            subtitle="先建好材料，马上进入试刻自动找合适功率"
            chevron
            disabled={busy || !libraryReady || readOnly}
            onClick={handleCreateAndTest}
            data-testid="add-material-test-btn"
          />
          <Row
            tile={<Tile tone="gray" icon={<Layers />} />}
            title="先借用相近材料的参数"
            subtitle="复制现成参考参数并标明“没试过”，之后随时能试刻改准"
            chevron
            disabled={busy || !libraryReady || readOnly || existingNames.length === 0}
            onClick={() => setBorrowPickerOpen((prev) => !prev)}
            data-testid="add-material-borrow-toggle"
          />
        </Group>

        {borrowPickerOpen && existingNames.length > 0 ? (
          <Group
            label="选一种相近材料借用参数"
            note="会复制参考参数并标明“没试过”，保存前仍会经过材料安全校验。"
          >
            {existingNames.map((matName) => {
              const look = materialLook(matName);
              const selected = matName === selectedSourceName;
              return (
                <Row
                  key={matName}
                  swatch={<Swatch image={look.swatch} />}
                  title={matName}
                  subtitle={formatThicknessSummary(materials[matName])}
                  selected={selected}
                  onClick={() => setBorrowSource(matName)}
                  data-testid={`borrow-source-${matName}`}
                />
              );
            })}
            <CardBlock>
              <Button
                variant="pri"
                busy={busy}
                disabled={!libraryReady || readOnly}
                onClick={handleBorrowSave}
                data-testid="add-material-borrow-confirm"
              >
                借用「{selectedSourceName}」的参数并添加
              </Button>
            </CardBlock>
          </Group>
        ) : null}

        <Group>
          <Disclosure title="更多：自己填初始参数" summary="手动填功率、速度">
            <div className="m-mat-stack">
              <div className="m-mat-grid2">
                <Field
                  label="初始功率"
                  type="number"
                  unit="%"
                  value={String(manualPower)}
                  onChange={setManualPower}
                  disabled={busy}
                />
                <Field
                  label="初始速度"
                  type="number"
                  unit="mm/min"
                  value={String(manualFeed)}
                  onChange={setManualFeed}
                  disabled={busy}
                />
              </div>
              {!surfaceOnly ? (
                <Field
                  label="顺带多加几个厚度（可选）"
                  value={extraThicknesses}
                  onChange={setExtraThicknesses}
                  placeholder="逗号分隔，例如 2, 5"
                  disabled={busy}
                />
              ) : null}
              <Button
                variant="pri"
                busy={busy}
                disabled={!libraryReady || readOnly}
                onClick={handleManualSave}
                data-testid="add-material-manual-save"
              >
                按以上参数添加
              </Button>
            </div>
          </Disclosure>
        </Group>
      </div>
    </Sheet>
  );
}
