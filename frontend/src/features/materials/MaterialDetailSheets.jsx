import React, { useEffect, useMemo, useState } from "react";
import { Trash2 } from "lucide-react";
import { postJson } from "../../api/client.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import { buildMaterialSavePayload } from "../../shared/materials/materialPayloads.js";
import {
  Button,
  CardBlock,
  Field,
  Group,
  Row,
  Sheet,
  Stepper,
  Switch,
  Warn,
} from "../../ui/index.js";
import {
  isSurfaceKey,
  resolveCellEditorValues,
  thicknessChipLabel,
} from "./materialLabState.js";

/** 添加一种厚度小弹层。 */
export function AddThicknessSheet({
  open,
  onClose,
  materialName,
  materialObj,
  libraryReady,
  readOnly,
  onAdded,
}) {
  const [thicknessMm, setThicknessMm] = useState(5);
  const [surfaceOnly, setSurfaceOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const handleSave = async () => {
    if (!libraryReady || readOnly || busy) return;
    const existing = materialObj?.thicknesses || {};
    const existingKeys = Object.keys(existing);
    const firstNumeric = existingKeys.find((k) => !isSurfaceKey(k));
    const sampleCell = (firstNumeric ? existing[firstNumeric]?.engrave?.raster : null)
      || existing.surface?.engrave?.raster
      || { laser_max_power: 400, feed_rate: 1500, passes: 1 };

    const powerPct = Math.max(1, Math.min(100, Math.round((Number(sampleCell.laser_max_power) || 400) / 10)));
    const feedRate = Math.max(60, Math.round(Number(sampleCell.feed_rate) || 1500));

    const payload = buildMaterialSavePayload({
      material: materialName,
      thickList: surfaceOnly ? [] : [thicknessMm],
      surfaceOnly,
      power: powerPct,
      feedRate,
      laserMode: "engrave",
      engravingMode: "raster",
      existingThicknesses: existing,
      paramsChanged: true,
      pruneMissingThicknesses: false,
    });

    setBusy(true);
    setError("");
    try {
      const res = await postJson("/api/material-lab/manage", payload);
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        const nextKey = surfaceOnly ? "surface" : String(thicknessMm);
        onAdded?.(nextKey);
        onClose?.("saved");
      } else {
        setError(res.data?.result || "添加厚度失败");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={`给「${materialName}」加一种厚度`}
      size="sm"
      canClose={!busy}
      headerLeft={null}
      data-testid="add-thickness-sheet"
      footer={
        <div className="m-mat-sheet-foot">
          <Button variant="sec" disabled={busy} onClick={() => onClose?.("cancel")}>
            取消
          </Button>
          <Button
            variant="pri"
            busy={busy}
            disabled={!libraryReady || readOnly}
            onClick={() => void handleSave()}
            data-testid="add-thickness-save-btn"
          >
            添加厚度
          </Button>
        </div>
      }
    >
      <div className="m-mat-stack">
        {error ? <Warn tone="error">{error}</Warn> : null}
        <Group note="新厚度会先复制当前材料的参考雕刻参数，之后可以单独改或试刻。">
          <Row
            title="不分厚度（只刻表面）"
            subtitle="适合阳极氧化铝、涂层金属等"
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
                  label="新厚度"
                  value={thicknessMm}
                  onChange={setThicknessMm}
                  min={0.1}
                  max={30}
                  step={0.5}
                  unit="mm"
                  disabled={busy}
                />
              }
            />
          ) : null}
        </Group>
      </div>
    </Sheet>
  );
}

/** 备注、别名与删除弹层（不做材料改名，删除前必先确认）。 */
export function MaterialManageSheet({
  open,
  onClose,
  materials,
  materialName,
  selectedThickness,
  thicknessCount,
  libraryReady,
  readOnly,
  onUpdated,
  onDeleteThickness,
  onDeleteMaterial,
}) {
  const matObj = materials?.[materialName] || null;
  const baseline = useMemo(
    () => resolveCellEditorValues(materials, materialName, selectedThickness, "raster"),
    [materials, materialName, selectedThickness],
  );
  const [aliases, setAliases] = useState("");
  const [notes, setNotes] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!open) return;
    setAliases(Array.isArray(matObj?.aliases) ? matObj.aliases.join(", ") : "");
    setNotes(baseline.notes || "");
    setError("");
    setBusy(false);
  }, [open, matObj, baseline.notes]);

  const handleSaveMeta = async () => {
    if (!libraryReady || readOnly || busy) return;
    const surface = isSurfaceKey(selectedThickness);
    const thickNum = Number(selectedThickness);
    if (!surface && (!Number.isFinite(thickNum) || thickNum <= 0)) {
      setError("当前厚度无效，无法保存备注");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const res = await postJson("/api/material-lab/manage", {
        action: "save",
        material: materialName,
        ...(surface ? { surface: true } : { thickness_mm: thickNum }),
        title: baseline.title || "",
        laser_mode: "engrave",
        engraving_mode: "raster",
        laser_min_power: baseline.minPower,
        laser_max_power: Math.round(baseline.maxPower),
        feed_rate: baseline.feedRate,
        travel_rate: baseline.travelRate,
        passes: baseline.passes,
        pixel_size_mm: baseline.pixelSize,
        threshold: baseline.threshold,
        notes: notes.trim(),
        aliases: aliases.split(/[,，\s]+/).map((s) => s.trim()).filter(Boolean),
      });
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        await onUpdated?.();
        onClose?.("saved");
      } else {
        setError(res.data?.result || "保存失败");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title="备注、别名与删除"
      size="sm"
      canClose={!busy}
      headerLeft={null}
      data-testid="material-manage-sheet"
      footer={
        !readOnly ? (
          <div className="m-mat-sheet-foot">
            <Button variant="sec" disabled={busy} onClick={() => onClose?.("cancel")}>
              取消
            </Button>
            <Button
              variant="pri"
              busy={busy}
              disabled={!libraryReady}
              onClick={() => void handleSaveMeta()}
              data-testid="material-meta-save-btn"
            >
              保存信息
            </Button>
          </div>
        ) : null
      }
    >
      <div className="m-mat-stack">
        {error ? <Warn tone="error">{error}</Warn> : null}

        <Group note="机器实测参数按材料名关联，暂不支持直接改名。">
          <Row title="材料名字" value={materialName} />
          <CardBlock className="m-mat-stack">
            <Field
              label="别的叫法（小智听到这些词也认得）"
              value={aliases}
              readOnly={readOnly}
              onChange={setAliases}
              placeholder="逗号分隔，例如 木牌, basswood"
              data-testid="material-meta-aliases"
            />
            <Field
              label="涂满备注（通用库）"
              type="textarea"
              rows={2}
              value={notes}
              readOnly={readOnly}
              onChange={setNotes}
              placeholder="例如：双面覆膜、浅色木纹"
              data-testid="material-meta-notes"
            />
          </CardBlock>
        </Group>

        {!readOnly ? (
          <Group note="删除前会再次确认，避免误删。">
            {thicknessCount > 1 ? (
              <Row
                leading={<Trash2 size={17} aria-hidden="true" />}
                title={
                  isSurfaceKey(selectedThickness)
                    ? "删掉「只刻表面」条目"
                    : `删掉 ${thicknessChipLabel(selectedThickness)} 这个厚度`
                }
                danger
                disabled={!libraryReady || busy}
                onClick={() => void onDeleteThickness?.()}
                data-testid="material-delete-thickness-btn"
              />
            ) : null}
            <Row
              leading={<Trash2 size={17} aria-hidden="true" />}
              title={`删掉「${materialName}」`}
              subtitle="删除这种材料的全部厚度与通用推荐"
              danger
              disabled={!libraryReady || busy}
              onClick={() => void onDeleteMaterial?.()}
              data-testid="material-delete-all-btn"
            />
          </Group>
        ) : null}
      </div>
    </Sheet>
  );
}
