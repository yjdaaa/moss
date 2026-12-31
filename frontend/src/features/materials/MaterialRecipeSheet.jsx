import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { History, RotateCcw } from "lucide-react";
import { findMachineMaterialEntry } from "../../shared/materials/machineMaterials.js";
import {
  LIBRARY_NOT_READY_REASON,
  formatPowerScaleHint,
  isSurfaceKey,
  percentToPowerScale,
  powerScaleToPercent,
  thicknessChipLabel,
} from "./materialLabState.js";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  Range,
  Row,
  Sheet,
  Stepper,
  Warn,
} from "../../ui/index.js";
import { MATERIAL_PURPOSE_LIST } from "./materialHelpers.js";
import { RecipeSlider } from "./RecipeSlider.jsx";
import { resolveRecipeRecommendations } from "./recipeSliderLogic.js";
import { useMaterialCell } from "./useMaterialCell.js";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/**
 * 材料详情单行参数编辑弹层（对标原型 rec）：
 * - 改功率、速度、遍数、线距（涂满/照片）及中间调（照片）；
 * - 连着已登记机器时，保存前必须由用户明确选「只给这台机器」还是「所有机器都用」，绝不预选；
 * - 通用库原有 `travel_rate` / `threshold` / `laser_min_power` / `title` / `notes` / `aliases`
 *   全部在 `useMaterialCell` 中保留并在保存时原样带回，不被默认值覆盖；
 * - 没读到真实材料库或只读端停用保存。
 */
export function MaterialRecipeSheet({
  open = false,
  onClose = null,
  materials = {},
  materialName = "",
  thicknessKey = "",
  mode = "raster",
  machine = null,
  libraryReady = true,
  readOnly = false,
  reloadLibrary = null,
  onSaved = null,
}) {
  const registeredMachine = machine?.registeredMachine || null;
  const currentTarget = machine?.target || "";
  const hasRegisteredMachine = Boolean(registeredMachine && currentTarget);
  const machineLabel = registeredMachine?.display_name || machine?.machineLabel || currentTarget;
  const isPhotoMode = mode === "photo";
  const isSurface = isSurfaceKey(thicknessKey);
  const purposeMeta = MATERIAL_PURPOSE_LIST.find((p) => p.mode === mode) || MATERIAL_PURPOSE_LIST[1];

  // r111 安全铁律：保存去向绝不预选，必须由用户明确选择
  const [saveTarget, setSaveTarget] = useState("");
  const [editedParams, setEditedParams] = useState(false);

  const cell = useMaterialCell({
    materials,
    materialName,
    thicknessKey,
    mode,
    registeredMachine,
    currentTarget,
    readOnly,
    libraryReady,
    refreshMachines: machine?.refreshMachines,
    setMachinesStatus: machine?.setMachines,
    reloadLibrary,
  });

  const { applyFromLibrary, flashStatus } = cell;

  // 打开或切换用途时在首帧绘制前同步灌入真实生效值，避免首帧闪旧值并清空保存位置（强制不预选）。
  // 同一份配方开着时，后台刷新材料库或机器列表只换对象引用，不得冲掉用户已调的数值和已选的保存位置。
  // 刚打开还没读到机器、或中途断线都不算换机器；真换成另一台才重来。
  const touchedRef = useRef(false);
  touchedRef.current = editedParams || Boolean(saveTarget);
  const loadedRef = useRef({ key: "", target: "" });
  useIsomorphicLayoutEffect(() => {
    if (!open || !materialName) {
      loadedRef.current = { key: "", target: "" };
      return;
    }
    const key = JSON.stringify([materialName, thicknessKey, mode]);
    const loaded = loadedRef.current;
    const switchedMachine = Boolean(loaded.target && currentTarget && loaded.target !== currentTarget);
    loadedRef.current = { key, target: currentTarget || (loaded.key === key ? loaded.target : "") };
    if (loaded.key === key && !switchedMachine && touchedRef.current) return;
    applyFromLibrary(materials, materialName, thicknessKey, mode, {
      preferMachine: true,
      machine: registeredMachine,
    });
    setSaveTarget("");
    setEditedParams(false);
    flashStatus("");
  }, [open, materialName, thicknessKey, mode, currentTarget, materials, registeredMachine, applyFromLibrary, flashStatus]);

  const matAliases = materials?.[materialName]?.aliases;
  const hasMachineOverride = Boolean(
    hasRegisteredMachine
    && findMachineMaterialEntry(registeredMachine, materialName, matAliases, thicknessKey, mode),
  );

  const powerPct = Math.max(0, Math.min(100, powerScaleToPercent(cell.maxPower)));
  const rawFeedRate = Number(cell.feedRate);
  const feedRateDisplay = Number.isFinite(rawFeedRate) ? Math.round(rawFeedRate) : 0;

  // 仅取真实来源（机器实测或通用推荐）作为滑杆推荐标记；拿不到真实来源时不标推荐、不吸附
  const recommendations = useMemo(
    () =>
      resolveRecipeRecommendations({
        materials,
        materialName,
        thicknessKey,
        mode,
        registeredMachine,
        saveTarget,
        libraryReady,
      }),
    [materials, materialName, thicknessKey, mode, registeredMachine, saveTarget, libraryReady],
  );
  const hasAnyRec = recommendations.power != null || recommendations.feedRate != null;

  const needsExplicitTargetChoice = hasRegisteredMachine;
  const targetReady = isPhotoMode
    ? hasRegisteredMachine && saveTarget === "machine"
    : !needsExplicitTargetChoice || saveTarget === "machine" || saveTarget === "library";

  const canSave = Boolean(libraryReady && !readOnly && !cell.saving && targetReady);

  const handleSelectSaveTarget = (nextTarget) => {
    setSaveTarget(nextTarget);
    if (!editedParams) {
      applyFromLibrary(materials, materialName, thicknessKey, mode, {
        preferMachine: nextTarget === "machine",
        machine: nextTarget === "machine" ? registeredMachine : null,
      });
    }
  };

  const handleSave = async (toSurface = false) => {
    if (!canSave) return;
    const effectiveTarget = isPhotoMode
      ? "machine"
      : needsExplicitTargetChoice
        ? saveTarget
        : "library";
    const outcome = await cell.saveTo(effectiveTarget, { toSurface });
    if (outcome?.ok) {
      onSaved?.(outcome);
      onClose?.("saved");
    }
  };

  const handleClearMachine = async () => {
    const outcome = await cell.clearMachine(mode);
    if (outcome?.ok) {
      applyFromLibrary(materials, materialName, thicknessKey, mode, {
        preferMachine: false,
        machine: null,
      });
      onSaved?.({ ok: true, cleared: true });
    }
  };

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={`${materialName} · ${purposeMeta.title}`}
      size="sm"
      canClose={!cell.saving}
      headerLeft={null}
      data-testid="material-recipe-sheet"
      footer={
        <div className="m-mat-sheet-foot">
          <Button variant="sec" disabled={cell.saving} onClick={() => onClose?.("cancel")}>
            取消
          </Button>
          <Button
            variant="pri"
            busy={cell.saving}
            disabled={!canSave}
            onClick={() => void handleSave(false)}
            data-testid="recipe-save-btn"
          >
            保存
          </Button>
        </div>
      }
    >
      <div className="m-mat-stack">
        {readOnly ? (
          <Warn tone="info">当前为只读连接，参数只能查看，修改请在电脑上进行。</Warn>
        ) : !libraryReady ? (
          <Warn tone="warn">{LIBRARY_NOT_READY_REASON}</Warn>
        ) : null}

        {cell.status ? (
          <Warn
            tone={cell.status.includes("失败") || cell.status.includes("异常") ? "error" : "info"}
            data-testid="recipe-status-note"
          >
            {cell.status}
          </Warn>
        ) : null}

        <Group
          label={`${isSurface ? "不分厚度（只刻表面）" : thicknessChipLabel(thicknessKey)} · ${purposeMeta.description}`}
        >
          <CardBlock className="m-mat-stack">
            <RecipeSlider
              label="功率"
              min={1}
              max={100}
              step={1}
              value={powerPct}
              unit="%"
              recommended={recommendations.power}
              recommendedSource={recommendations.source || ""}
              snapRadius={2}
              disabled={readOnly || cell.saving}
              onChange={(val) => {
                setEditedParams(true);
                cell.setMaxPower(percentToPowerScale(val));
              }}
              data-testid="recipe-power-range"
            />

            <RecipeSlider
              label="速度"
              min={100}
              max={6000}
              step={50}
              value={feedRateDisplay}
              unit="mm/min"
              recommended={recommendations.feedRate}
              recommendedSource={recommendations.source || ""}
              snapRadius={150}
              disabled={readOnly || cell.saving}
              onChange={(val) => {
                setEditedParams(true);
                cell.setFeedRate(val);
              }}
              data-testid="recipe-speed-range"
            />
            {!readOnly && hasAnyRec ? (
              <p className="m-mat-inline-note">拖到推荐值附近会轻轻吸住</p>
            ) : null}
          </CardBlock>

          <Row
            title="走几遍"
            trailing={
              <Stepper
                label="走几遍"
                value={Number(cell.passes) || 1}
                onChange={(val) => {
                  setEditedParams(true);
                  cell.setPasses(val);
                }}
                min={1}
                max={5}
                step={1}
                unit="遍"
                disabled={readOnly || cell.saving}
                data-testid="recipe-passes-stepper"
              />
            }
          />

          {mode === "raster" || mode === "photo" ? (
            <Row
              title="线有多密（线距）"
              subtitle="越小越细腻，雕刻时间也越长"
              trailing={
                <Stepper
                  label="线距"
                  value={Number(cell.pixelSize) > 0 ? Number(cell.pixelSize) : 0.1}
                  onChange={(val) => {
                    setEditedParams(true);
                    cell.setPixelSize(val);
                  }}
                  min={0.02}
                  max={1}
                  step={0.01}
                  unit="mm"
                  disabled={readOnly || cell.saving}
                  data-testid="recipe-interval-stepper"
                />
              }
            />
          ) : null}

          {isPhotoMode ? (
            <CardBlock>
              <Range
                label="照片中间调"
                min={0.4}
                max={2.5}
                step={0.05}
                value={Number(cell.midtoneGamma) || 1}
                valueText={Number(cell.midtoneGamma || 1).toFixed(2)}
                disabled={readOnly || cell.saving}
                onChange={(val) => {
                  setEditedParams(true);
                  cell.setMidtoneGamma(val);
                }}
                data-testid="recipe-midtone-range"
              />
            </CardBlock>
          ) : null}
        </Group>

        {/* 存给谁用：安全铁律 — 连着已登记机器时必须由用户自己选，绝不预选 */}
        {!readOnly ? (
          isPhotoMode ? (
            hasRegisteredMachine ? (
              <Group
                label="存给谁用（请先选择）"
                note="通用材料库没有单独的照片槽位，照片参数只存给这台机器。"
                data-testid="recipe-save-target-group"
              >
                <Row
                  role="radio"
                  aria-checked={saveTarget === "machine"}
                  title={`只给这台机器（${machineLabel}）`}
                  subtitle="只影响这台机器的照片雕刻，换一台机器不受影响"
                  selected={saveTarget === "machine"}
                  onClick={() => handleSelectSaveTarget("machine")}
                  data-testid="recipe-target-machine"
                />
              </Group>
            ) : (
              <Warn tone="warn" data-testid="recipe-photo-need-machine">
                照片参数只按单台机器保存。请先连接已登记的雕刻机，再单独调整照片参数。
              </Warn>
            )
          ) : hasRegisteredMachine ? (
            <Group
              label="存给谁用（请先选择）"
              note={
                saveTarget
                  ? "存好后，刻字、画板和小智都会用新的值。"
                  : "为避免改串范围，保存前请先明确选「只给这台机器」或「所有机器都用」。"
              }
              data-testid="recipe-save-target-group"
            >
              <Row
                role="radio"
                aria-checked={saveTarget === "machine"}
                title={`只给这台机器（${machineLabel}）`}
                subtitle="换一台机器不受影响，不动通用推荐"
                selected={saveTarget === "machine"}
                onClick={() => handleSelectSaveTarget("machine")}
                data-testid="recipe-target-machine"
              />
              <Row
                role="radio"
                aria-checked={saveTarget === "library"}
                title="所有机器都用"
                subtitle="改的是通用推荐值，其他机器没有实测值时也会用它"
                selected={saveTarget === "library"}
                onClick={() => handleSelectSaveTarget("library")}
                data-testid="recipe-target-library"
              />
            </Group>
          ) : (
            <Group note="当前未连接已登记机器，保存会写入通用推荐值；连上机器后可以只给那台机器单独保存实测值。" />
          )
        ) : null}

        {!readOnly ? (
          <Group>
            <Row
              leading={<History size={17} aria-hidden="true" />}
              title="用上次刻的参数"
              subtitle="从最近一次雕刻任务里提取真实功率和速度"
              chevron
              disabled={!libraryReady || cell.saving}
              onClick={() => {
                setEditedParams(true);
                void cell.applyRecent();
              }}
              data-testid="recipe-apply-recent-btn"
            />
            {hasMachineOverride ? (
              <Row
                leading={<RotateCcw size={17} aria-hidden="true" />}
                title="恢复成通用推荐"
                subtitle={`清除「${machineLabel}」上的实测值，回到通用推荐`}
                danger
                chevron
                disabled={Boolean(cell.clearingMode) || cell.saving}
                onClick={() => void handleClearMachine()}
                data-testid="recipe-clear-machine-btn"
              />
            ) : null}
          </Group>
        ) : null}

        <Group>
          <Disclosure title="更多：精确数值与通用库字段" summary="速度、空走、标题备注">
            <div className="m-mat-stack">
              <div className="m-mat-grid2">
                <Field
                  label="精确功率"
                  type="number"
                  unit="%"
                  hint={formatPowerScaleHint(cell.maxPower, { withScale: true })}
                  value={String(powerPct)}
                  readOnly={readOnly}
                  onChange={(val) => {
                    setEditedParams(true);
                    const scale = percentToPowerScale(val);
                    if (Number.isFinite(scale)) cell.setMaxPower(scale);
                  }}
                />
                <Field
                  label="精确速度"
                  type="number"
                  unit="mm/min"
                  value={String(cell.feedRate)}
                  readOnly={readOnly}
                  onChange={(val) => {
                    setEditedParams(true);
                    cell.setFeedRate(Number(val));
                  }}
                />
              </div>
              {!isPhotoMode ? (
                <>
                  <div className="m-mat-grid2">
                    <Field
                      label="空走速度"
                      type="number"
                      unit="mm/min"
                      value={String(cell.travelRate)}
                      readOnly={readOnly}
                      onChange={(val) => { setEditedParams(true); cell.setTravelRate(Number(val)); }}
                    />
                    <Field
                      label="最小功率（S 值）"
                      type="number"
                      value={String(cell.minPower)}
                      readOnly={readOnly}
                      onChange={(val) => { setEditedParams(true); cell.setMinPower(Number(val)); }}
                    />
                  </div>
                  <Field
                    label="条目标题（仅通用库）"
                    value={cell.entryTitle}
                    readOnly={readOnly}
                    onChange={(val) => { setEditedParams(true); cell.setEntryTitle(val); }}
                    placeholder="例如：浅色文字、深色照片"
                  />
                  <Field
                    label="工艺备注（仅通用库）"
                    value={cell.notes}
                    readOnly={readOnly}
                    onChange={(val) => { setEditedParams(true); cell.setNotes(val); }}
                    placeholder="例如：双面覆膜、浅色木纹"
                  />
                  {!readOnly && !isSurface && mode !== "cut" ? (
                    <Button
                      variant="sec"
                      size="sm"
                      disabled={!libraryReady || cell.saving}
                      onClick={() => void handleSave(true)}
                      data-testid="recipe-save-surface-btn"
                    >
                      另存为不分厚度（只刻表面）
                    </Button>
                  ) : null}
                </>
              ) : null}
            </div>
          </Disclosure>
        </Group>
      </div>
    </Sheet>
  );
}
