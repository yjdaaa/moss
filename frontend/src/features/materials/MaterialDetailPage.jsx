import React, { useEffect, useMemo, useState } from "react";
import { Grid3X3, Layers, Plus, Trash2 } from "lucide-react";
import { postJson } from "../../api/client.js";
import { showConfirm } from "../../ui/appDialog.js";
import { writeLocalSafe } from "./lab/labStorage.js";
import {
  LIBRARY_NOT_READY_REASON,
  isSurfaceKey,
  resolveCellEditorValues,
  thicknessChipLabel,
} from "./materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import {
  Button,
  CardBlock,
  Empty,
  Field,
  Group,
  LinkButton,
  Row,
  Segmented,
  Sheet,
  Stepper,
  Swatch,
  Switch,
  Tile,
  Warn,
} from "../../ui/index.js";
import { MaterialRecipeSheet } from "./MaterialRecipeSheet.jsx";
import { buildDetailPurposeRows, sortedThicknessKeys } from "./materialHelpers.js";
import { buildMaterialSavePayload } from "../../shared/materials/materialPayloads.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import "./materials.css";

/** 添加一种厚度小弹层。 */
function AddThicknessSheet({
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
            title="表面通用（不分厚度）"
            subtitle="只刻表面时使用"
            trailing={
              <Switch
                label="表面通用"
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
function MaterialManageSheet({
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
          <CardBlock className="m-mat-stack">
            <Field label="材料名字（不可改名）" value={materialName} readOnly />
            <Field
              label="别的叫法（小智听到这些词也认得）"
              value={aliases}
              readOnly={readOnly}
              onChange={setAliases}
              placeholder="逗号分隔，例如 木牌, basswood"
              data-testid="material-meta-aliases"
            />
            <Field
              label="备注"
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
                title={`删掉 ${thicknessChipLabel(selectedThickness)} 这个厚度`}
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

/**
 * 材料详情页（对标原型 matd.html）：
 * - 真实小样图、厚度切换、描边 / 涂满 / 照片 / 切断四行参数；
 * - 点任一行进入 `MaterialRecipeSheet`（保存前必选“只给这台机器”还是“所有机器都用”，不预选）；
 * - 提供「试刻一小块，自动挑」、「用它刻东西」、「备注、别名与删除」（不做材料改名，删除先确认）。
 */
export function MaterialDetailPage({
  name = "",
  connectionStatus = null,
  embedded = false,
  hideInlineBack = false,
  onBack = null,
  onStartTestBurn = null,
  onUseMaterial = null,
  onDeleted = null,
  library: externalLibrary = null,
  machine: externalMachine = null,
}) {
  const internalMachine = useCurrentMachine(connectionStatus, { autoFetchMachines: !externalMachine });
  const machine = externalMachine || internalMachine;

  const internalLibrary = useMaterialLibrary({
    autoLoad: !externalLibrary,
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });
  const library = externalLibrary || internalLibrary;

  const { materials, ready, loaded, error, retrying, readOnly, retry, reload, deleteMaterial } = library;
  const materialObj = materials?.[name] || null;
  const thicknessKeys = useMemo(() => sortedThicknessKeys(materialObj), [materialObj]);

  const [selectedThickness, setSelectedThickness] = useState("");
  const effectiveThickness = thicknessKeys.includes(selectedThickness)
    ? selectedThickness
    : thicknessKeys[0] || "";

  const [editingMode, setEditingMode] = useState("");
  const [addThicknessOpen, setAddThicknessOpen] = useState(false);
  const [manageOpen, setManageOpen] = useState(false);

  const look = materialLook(name);
  const purposeView = useMemo(
    () =>
      buildDetailPurposeRows({
        materialsMap: materials,
        materialName: name,
        thicknessKey: effectiveThickness,
        registeredMachine: machine.registeredMachine,
      }),
    [materials, name, effectiveThickness, machine.registeredMachine],
  );

  const handleUseMaterial = () => {
    if (name) writeLocalSafe("laser-forge-mat", name);
    if (effectiveThickness) writeLocalSafe("laser-forge-thick", effectiveThickness);
    onUseMaterial?.({ material: name, thickness: effectiveThickness });
  };

  const handleDeleteCurrentThickness = async () => {
    if (!name || !effectiveThickness || readOnly || !ready) return;
    const surface = isSurfaceKey(effectiveThickness);
    const label = thicknessChipLabel(effectiveThickness);
    const confirmed = await showConfirm(
      `确定删除「${name}」的 ${label} ${surface ? "条目" : "厚度规格"}及其下的全部参数吗？`,
      {
        title: "删除当前厚度",
        tone: "warning",
        danger: true,
        defaultFocus: "cancel",
        confirmText: "删除厚度",
        cancelText: "取消",
      },
    );
    if (!confirmed) return;

    const res = await postJson("/api/material-lab/manage", {
      action: "delete",
      material: name,
      ...(surface ? { surface: true } : { thickness_mm: Number(effectiveThickness) }),
      confirmed: true,
    });
    if (res.ok && res.data?.success) {
      notifyMaterialsUpdated();
      await reload({ material: name });
      setManageOpen(false);
    }
  };

  const handleDeleteAll = async () => {
    const outcome = await deleteMaterial(name);
    if (outcome?.ok) {
      setManageOpen(false);
      onDeleted?.(name);
      onBack?.();
    }
  };

  return (
    <div
      className={`m-mat-page${embedded ? " is-embedded" : ""}`}
      data-testid="material-detail-page"
      data-material-name={name}
      data-selected-thickness={effectiveThickness}
    >
      <header className="m-mat-head">
        {onBack && !hideInlineBack && !embedded ? (
          <div className="m-mat-head-back">
            <LinkButton back onClick={onBack} data-testid="material-detail-back">
              材料
            </LinkButton>
          </div>
        ) : null}
        <div className="m-mat-title-row">
          <Swatch size="lg" image={look.swatch} />
          {embedded ? (
            <h2 className="m-split-h2">{name || "未命名材料"}</h2>
          ) : (
            <h1 className="m-mat-h1">{name || "未命名材料"}</h1>
          )}
        </div>
      </header>

      {readOnly ? (
        <div className="m-mat-banner">
          <Warn tone="info">当前为只读连接：参数只能查看，修改请在电脑上进行。</Warn>
        </div>
      ) : null}

      {error ? (
        <div className="m-mat-banner">
          <Warn
            tone="error"
            title="材料库没读到"
            action={
              <Button variant="sec" size="sm" busy={retrying} onClick={() => void retry()}>
                重试
              </Button>
            }
          >
            {error}。读到之前停用保存，避免默认值盖掉已有参数。
          </Warn>
        </div>
      ) : null}

      {loaded && !error && !materialObj ? (
        <Group>
          <CardBlock>
            <Empty
              icon={<Layers />}
              title={`找不到「${name}」`}
              detail="这种材料可能已被删除或还没导入。"
              actions={
                onBack ? (
                  <Button variant="pri" size="sm" onClick={onBack}>
                    返回材料列表
                  </Button>
                ) : null
              }
            />
          </CardBlock>
        </Group>
      ) : (
        <>
          <Group label="厚度">
            <CardBlock>
              <div className="m-mat-th-bar">
                <Segmented
                  label="材料厚度"
                  value={effectiveThickness}
                  onChange={setSelectedThickness}
                  options={thicknessKeys.map((key) => ({
                    value: key,
                    label: isSurfaceKey(key) ? "表面" : `${key} mm`,
                  }))}
                  data-testid="material-thickness-seg"
                />
                {!readOnly ? (
                  <button
                    type="button"
                    className="m-mat-th-add"
                    aria-label="加一种厚度"
                    title={ready ? "加一种厚度" : LIBRARY_NOT_READY_REASON}
                    disabled={!ready}
                    onClick={() => setAddThicknessOpen(true)}
                    data-testid="material-add-thickness-btn"
                  >
                    <Plus aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            </CardBlock>
          </Group>

          <Group
            label="用多大功率、多快"
            note={purposeView.headerNotice || undefined}
            data-testid="material-purpose-group"
          >
            {purposeView.rows.map((row) => (
              <Row
                key={row.mode}
                title={row.title}
                subtitle={row.subtitle}
                value={row.valueText}
                chevron
                onClick={() => setEditingMode(row.mode)}
                data-testid={`material-purpose-${row.mode}`}
                data-source-kind={row.sourceKind}
              />
            ))}
          </Group>

          <Group>
            <Row
              tile={<Tile tone="indigo" icon={<Grid3X3 />} />}
              title="试刻一小块，自动挑"
              subtitle="刻一片深浅不同的格子，拍张照就行"
              chevron
              onClick={() =>
                onStartTestBurn?.({
                  material: name,
                  thickness: effectiveThickness,
                  purpose: "raster",
                })
              }
              data-testid="material-detail-test-btn"
            />
          </Group>

          <Group>
            <Row
              title="用它刻东西"
              chevron
              onClick={handleUseMaterial}
              data-testid="material-detail-use-btn"
            />
            <Row
              title="备注、别名与删除"
              chevron
              onClick={() => setManageOpen(true)}
              data-testid="material-detail-manage-btn"
            />
          </Group>
        </>
      )}

      <MaterialRecipeSheet
        open={Boolean(editingMode)}
        onClose={() => setEditingMode("")}
        materials={materials}
        materialName={name}
        thicknessKey={effectiveThickness}
        mode={editingMode || "raster"}
        machine={machine}
        libraryReady={ready}
        readOnly={readOnly}
        reloadLibrary={reload}
      />

      <AddThicknessSheet
        open={addThicknessOpen}
        onClose={() => setAddThicknessOpen(false)}
        materialName={name}
        materialObj={materialObj}
        libraryReady={ready}
        readOnly={readOnly}
        onAdded={(nextKey) => {
          setSelectedThickness(nextKey);
          void reload({ material: name, thickness: nextKey });
        }}
      />

      <MaterialManageSheet
        open={manageOpen}
        onClose={() => setManageOpen(false)}
        materials={materials}
        materialName={name}
        selectedThickness={effectiveThickness}
        thicknessCount={thicknessKeys.length}
        libraryReady={ready}
        readOnly={readOnly}
        onUpdated={() => reload({ material: name, thickness: effectiveThickness })}
        onDeleteThickness={handleDeleteCurrentThickness}
        onDeleteMaterial={handleDeleteAll}
      />
    </div>
  );
}
