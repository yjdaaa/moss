import { useCallback } from "react";
import { markWizardStep, readWizardState, wizardMaterialKey, writeWizardState } from "./calibrationWizard.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";
import { buildSaveBestCellDialogOptions } from "./testBurnDialog.js";
import {
  buildSaveBestCellRequest,
  buildSaveBestCellWizardNote,
  formatSaveBestCellSuccessStatus,
  resolveSaveBestCellMeta,
} from "./testBurnSession.js";

/**
 * 试刻选格写回子 Hook（【安全】：永远按测试记录里绑定的材料、厚度与用途写回，绝不用当前选中项）。
 */
export function useTestBurnCellSave({
  readOnly,
  material,
  thickness,
  matrixMode,
  matrixTestType,
  currentLabTarget,
  registeredMachine,
  selectedCellNum,
  beginSaveCell,
  setMatrixStatus,
  revertSaveCell,
  finishSaveCell,
  matrixPreviewRef,
  matrixIdRef,
  savingCellRef,
  askSaveTargetRef,
  postJsonRef,
  onSelectModeAfterSaveRef,
  onWizardChangeRef,
  machineRef,
  onReloadLibraryRef,
}) {
  const handleSaveBestCell = useCallback(
    async (cellIndex, { saveTo: explicitSaveTo = null, record = null } = {}) => {
      const activePreview = record || matrixPreviewRef.current;
      const activeId = activePreview?.calibration_id || matrixIdRef.current;
      if (!activeId || savingCellRef.current || readOnly) return { ok: false, cancelled: true };

      const {
        cellNumber,
        targetMat,
        targetThick,
        targetLaserMode,
        targetEngravingMode,
        targetUiMode,
        cell,
      } = resolveSaveBestCellMeta({
        activePreview,
        cellIndex,
        material,
        thickness,
        matrixMode,
      });

      let saveTo = explicitSaveTo;
      const machineTarget = currentLabTarget;
      const machineLabel = registeredMachine?.display_name || machineTarget;
      if (!saveTo && registeredMachine && machineTarget && askSaveTargetRef.current) {
        const chosen = await askSaveTargetRef.current(
          buildSaveBestCellDialogOptions({
            cellNumber,
            targetMat,
            targetThick,
            targetUiMode,
            cell,
            activePreview,
            machineLabel,
          }),
        );
        if (!chosen) return { ok: false, cancelled: true };
        if (matrixIdRef.current !== activeId || savingCellRef.current) return { ok: false, cancelled: true };
        saveTo = chosen;
      }

      savingCellRef.current = true;
      const prevSelectedCellNum = selectedCellNum;
      beginSaveCell(cellNumber);

      try {
        const res = await postJsonRef.current(
          "/api/material-lab/select-cell",
          buildSaveBestCellRequest({
            activeId,
            activePreview,
            cellNumber,
            targetMat,
            targetThick,
            targetLaserMode,
            targetEngravingMode,
            saveTo,
            machineTarget,
          }),
        );
        if (res.ok && res.data?.success) {
          const savedSurface = res.data.result?.selected_cell?.surface === true || activePreview?.surface_entry === true;
          const thickDesc = savedSurface ? "表面通用" : `${targetThick} mm`;
          setMatrixStatus(
            formatSaveBestCellSuccessStatus({
              cellNumber,
              targetMat,
              thickDesc,
              saveTo,
              machineLabel,
            }),
          );
          onSelectModeAfterSaveRef.current?.(targetUiMode);

          if (targetLaserMode !== "cut" && targetEngravingMode === "raster") {
            const wizardStep = activePreview?.test_type === "interval" ? "interval" : "matrix";
            const wizardThickness = savedSurface
              ? "surface"
              : Number(thickness) === targetThick ? String(thickness) : String(targetThick);
            const nextWizard = markWizardStep(readWizardState(), wizardStep, "done", {
              materialKey: wizardMaterialKey(targetMat, wizardThickness),
              note: buildSaveBestCellWizardNote({ wizardStep, cell, cellNumber }),
            });
            writeWizardState(nextWizard);
            onWizardChangeRef.current?.(nextWizard);
          }

          notifyMaterialsUpdated();
          if (saveTo === "machine" || saveTo === "both") {
            await machineRef.current?.refreshMachines?.();
          }
          if (saveTo !== "machine") {
            await onReloadLibraryRef.current?.({
              material: targetMat,
              thickness: savedSurface ? "surface" : String(targetThick),
              mode: targetUiMode,
            });
          }
          return {
            ok: true,
            cellNumber,
            cell,
            material: targetMat,
            thickness: savedSurface ? "surface" : String(targetThick),
            mode: targetUiMode,
            testType: activePreview?.test_type || matrixTestType,
            saveTo: saveTo || "library",
            machineLabel,
          };
        }
        const errText = res.data?.result || "错误";
        revertSaveCell(prevSelectedCellNum, `保存单元格失败: ${errText}`);
        return { ok: false, error: errText };
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        revertSaveCell(prevSelectedCellNum, `保存单元格网络异常: ${msg}`);
        return { ok: false, error: msg };
      } finally {
        savingCellRef.current = false;
        finishSaveCell();
      }
    },
    [
      readOnly,
      material,
      thickness,
      matrixMode,
      matrixTestType,
      currentLabTarget,
      registeredMachine,
      selectedCellNum,
      beginSaveCell,
      setMatrixStatus,
      revertSaveCell,
      finishSaveCell,
      matrixPreviewRef,
      matrixIdRef,
      savingCellRef,
      askSaveTargetRef,
      postJsonRef,
      onSelectModeAfterSaveRef,
      onWizardChangeRef,
      machineRef,
      onReloadLibraryRef,
    ],
  );

  return { handleSaveBestCell };
}
