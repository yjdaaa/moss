import React, { useState, useEffect, useRef, useCallback } from "react";
import {
  Bookmark,
  Download,
  Upload,
  Grid,
  Send,
  Square,
  ArrowUpRight,
} from "lucide-react";
import { usePhoneLayout } from "../shared/lib/phoneLayout.js";
import { MaterialModal } from "../components/MaterialModal.jsx";
import { FoldHeader } from "../components/FoldHeader.jsx";
import { CalibrationWizard } from "../features/materials/CalibrationWizard.jsx";
import { readWizardState, writeWizardState } from "../features/materials/calibrationWizard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import {
  LIBRARY_NOT_READY_REASON,
  isSurfaceKey,
  resolveMaterialLabSelection,
  resolveMatrixModeParams,
} from "../features/materials/materialLabState.js";
import { readLocalSafe, writeLocalSafe } from "../features/materials/lab/labStorage.js";
import { LabLibraryPanel } from "../features/materials/lab/LabLibraryPanel.jsx";
import { LabParamsPanel } from "../features/materials/lab/LabParamsPanel.jsx";
import { LabMatrixSettings } from "../features/materials/lab/LabMatrixSettings.jsx";
import { LabConnectionBar } from "../features/materials/lab/LabConnectionBar.jsx";
import { LabMatrixGrid } from "../features/materials/lab/LabMatrixGrid.jsx";
import { MaterialSaveTargetModal } from "../features/materials/lab/MaterialSaveTargetModal.jsx";
import { useCurrentMachine } from "../features/materials/useCurrentMachine.js";
import { useMaterialLibrary } from "../features/materials/useMaterialLibrary.js";
import { useMaterialCell } from "../features/materials/useMaterialCell.js";
import { useTestBurn } from "../features/materials/useTestBurn.js";

export function MaterialLabPage({
  onNavigate,
  connectionStatus = null,
  setConnectionStatus: _setConnectionStatus = null,
  onOpenConnection = null,
  dryRunStatus = null,
}) {
  // Modal State
  const [showMaterialModal, setShowMaterialModal] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  // 手机上先看材料与参数，标定向导排在最后且默认收起
  const phone = usePhoneLayout();
  const [materialModalData, setMaterialModalData] = useState(null);
  const [saveTargetPrompt, setSaveTargetPrompt] = useState(null);
  const saveTargetResolverRef = useRef(null);

  const askSaveTarget = useCallback((promptConfig) => {
    if (saveTargetResolverRef.current) {
      saveTargetResolverRef.current(null);
      saveTargetResolverRef.current = null;
    }
    return new Promise((resolve) => {
      saveTargetResolverRef.current = resolve;
      setSaveTargetPrompt(promptConfig);
    });
  }, []);

  const finishSaveTarget = useCallback((choice) => {
    setSaveTargetPrompt(null);
    const resolve = saveTargetResolverRef.current;
    saveTargetResolverRef.current = null;
    resolve?.(choice);
  }, []);

  useEffect(() => () => {
    if (saveTargetResolverRef.current) {
      saveTargetResolverRef.current(null);
      saveTargetResolverRef.current = null;
    }
  }, []);

  // Selected Material & Thickness & Mode
  const [selectedMaterial, setSelectedMaterial] = useState(() => readLocalSafe("laser-forge-mat", "椴木") || "椴木");
  const [selectedThickness, setSelectedThickness] = useState(() => readLocalSafe("laser-forge-thick", "3") || "3");
  const [activeMode, setActiveMode] = useState("raster"); // raster, outline, cut

  const selectedMaterialRef = useRef(selectedMaterial);
  const selectedThicknessRef = useRef(selectedThickness);
  const activeModeRef = useRef(activeMode);
  selectedMaterialRef.current = selectedMaterial;
  selectedThicknessRef.current = selectedThickness;
  activeModeRef.current = activeMode;

  // 首次标定向导进度（r40）：存本机，跟材料的步骤按“材料|厚度”分开
  const [wizard, setWizard] = useState(() => readWizardState());
  const updateWizard = useCallback((next) => {
    setWizard(next);
    writeWizardState(next);
  }, []);

  // 当前机器上下文（行程、运动、填充、名册、连接态）
  const machine = useCurrentMachine(connectionStatus);
  const effectiveWorkspaceLimits = machine.limits;

  // 用于材料库重载完成后回写参数编辑器与矩阵表面限制的稳定桥接
  const applyEditorRef = useRef(null);
  const clampSurfaceRef = useRef(null);

  const library = useMaterialLibrary({
    onBootstrapped: (mats, preferred = {}) => {
      if (preferred.material !== undefined) selectedMaterialRef.current = preferred.material;
      if (preferred.thickness !== undefined) selectedThicknessRef.current = preferred.thickness;
      if (preferred.mode !== undefined) activeModeRef.current = preferred.mode;

      const targetMat = preferred.material ?? selectedMaterialRef.current;
      const targetThick = preferred.thickness ?? selectedThicknessRef.current;
      const sel = resolveMaterialLabSelection(mats, targetMat, targetThick);
      const rawMode = preferred.mode ?? activeModeRef.current;
      const targetMode = isSurfaceKey(sel.thickness) && rawMode === "cut" ? "raster" : rawMode;
      setSelectedMaterial(sel.material);
      setSelectedThickness(sel.thickness);
      if (targetMode !== activeModeRef.current) {
        setActiveMode(targetMode);
      }
      if (isSurfaceKey(sel.thickness)) {
        clampSurfaceRef.current?.();
      }
      applyEditorRef.current?.(mats, sel.material, sel.thickness, targetMode);
    },
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });

  const {
    materials,
    sourcePath,
    ready: libraryReady,
    error: loadError,
    retrying,
    readOnly,
    searchQuery,
    setSearchQuery,
    filteredMaterials,
    reload: loadBootstrap,
    retry: handleRetryLoad,
    exportLibrary: handleExport,
    importLibraryFile,
  } = library;

  // 试刻与校准矩阵 hook
  const testBurn = useTestBurn({
    machine,
    connectionStatus,
    dryRunStatus,
    materials,
    material: selectedMaterial,
    thickness: selectedThickness,
    readOnly,
    askSaveTarget,
    onWizardChange: updateWizard,
    onSelectModeAfterSave: setActiveMode,
    onReloadLibrary: loadBootstrap,
    onIntentApplied: (intent) => {
      if (intent?.testType === "card" || intent?.testType === "interval") {
        setActiveMode("raster");
      }
      if (intent?.testType === "card") {
        try {
          document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
        } catch {
          // 滚动失败不影响选中
        }
      }
    },
  });
  clampSurfaceRef.current = testBurn.clampSurfaceMatrixMode;

  // 挂载携带测试卡跳转意图时滚到校准矩阵卡
  useEffect(() => {
    if (testBurn.initialIntent?.testType === "card") {
      try {
        document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
      } catch {
        // 滚动失败不影响选中
      }
    }
  }, [testBurn.initialIntent]);

  // 单条材料参数编辑 hook
  const cell = useMaterialCell({
    materials,
    materialName: selectedMaterial,
    thicknessKey: selectedThickness,
    mode: activeMode,
    registeredMachine: machine.registeredMachine,
    currentTarget: machine.target,
    readOnly,
    libraryReady,
    refreshMachines: machine.refreshMachines,
    setMachinesStatus: machine.setMachines,
    reloadLibrary: loadBootstrap,
    askSaveTarget,
    onAppliedRecent: (next) => {
      setSelectedMaterial(next.material);
      setSelectedThickness(next.thickness);
      setActiveMode(next.mode);
      testBurn.changeMatrixMode(next.mode);
    },
  });
  applyEditorRef.current = cell.applyFromLibrary;

  const handleSelectMaterialAndThick = (matName, thickKey) => {
    const nextMode = isSurfaceKey(thickKey) && activeMode === "cut" ? "raster" : activeMode;
    setSelectedMaterial(matName);
    setSelectedThickness(thickKey);
    if (nextMode !== activeMode) setActiveMode(nextMode);
    if (isSurfaceKey(thickKey) && testBurn.matrixMode === "cut") testBurn.changeMatrixMode("raster");
    writeLocalSafe("laser-forge-mat", matName);
    writeLocalSafe("laser-forge-thick", thickKey);
    cell.applyFromLibrary(materials, matName, thickKey, nextMode);
  };

  const handleModeChange = (mode) => {
    setActiveMode(mode);
    testBurn.changeMatrixMode(mode);
    cell.applyFromLibrary(materials, selectedMaterial, selectedThickness, mode);
  };

  const handleApplyToWorkbench = () => {
    if (selectedMaterial) {
      writeLocalSafe("laser-forge-mat", selectedMaterial);
    }
    if (selectedThickness) {
      writeLocalSafe("laser-forge-thick", selectedThickness);
    }
    onNavigate?.("/");
  };

  const handleImportFile = async (e) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    await importLibraryFile(file);
  };

  const prepareWizardMatrix = (kind) => {
    setActiveMode("raster");
    cell.applyFromLibrary(materials, selectedMaterial, selectedThickness, "raster");
    testBurn.applyWizardMatrixPreset(kind);
    try {
      document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
    } catch {
      // 滚动失败不影响设置
    }
  };

  const currentMatThicknesses = Object.keys(materials[selectedMaterial]?.thicknesses || {});
  const matrixModeInfo = resolveMatrixModeParams(testBurn.matrixMode);

  return (
    <div className="material-lab-page ob-page">
      {readOnly && (
        <div role="note" className="lab-box">
          已连接电脑 MOSS：材料只能查看和用于加工，修改请在电脑上进行。
        </div>
      )}
      {loadError && (
        <div role="alert" className="lab-box lab-load-error" id="lab-load-error">
          <span>{loadError}{readOnly ? "" : "。读到之前先停用新建、导入和保存，避免盖掉已有参数。"}</span>
          <button type="button" className="btn btn-ghost" id="lab-load-retry" onClick={() => void handleRetryLoad()} disabled={retrying}>
            {retrying ? "正在读取…" : "重试"}
          </button>
        </div>
      )}
      {machine.machinesError && (
        <div role="alert" className="lab-box">
          {machine.machinesError}
        </div>
      )}
      {/* 工具条：页面标题已在顶栏；展示当前库内材料数量，文件路径放悬停提示 */}
      <div className="ob-toolbar">
        <div className="ob-toolbar-info" title={sourcePath ? `材料库文件：${sourcePath}` : undefined}>
          {libraryReady ? (
            <span>共 {Object.keys(materials).length} 种材料{selectedMaterial ? ` · 当前：${selectedMaterial}` : ""}</span>
          ) : null}
        </div>

        <div className="lab-row">
          {onNavigate && selectedMaterial && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={handleApplyToWorkbench}
              title="带着当前选中的材质与厚度前往雕刻工作台"
            >
              <ArrowUpRight size={13} className="lab-icon" />
              去工作台使用
            </button>
          )}
          {!readOnly && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => void cell.applyRecent()}
              disabled={!libraryReady}
              title={libraryReady ? "从最近的工作流提取真实加工参数" : LIBRARY_NOT_READY_REASON}
            >
              <Bookmark size={13} className="lab-icon" />
              套用最近
            </button>
          )}
          {/* 手机上只留常用两个，导出 / 导入收进“更多”；电脑上四个平铺 */}
          <button
            type="button"
            className="btn btn-ghost lab-more-toggle"
            aria-expanded={moreOpen}
            onClick={() => setMoreOpen((value) => !value)}
          >
            更多
          </button>
          <div className={`lab-more${moreOpen ? " is-open" : ""}`}>
            <button type="button" className="btn btn-ghost" onClick={() => void handleExport()} title="导出材料库 JSON">
              <Download size={13} className="lab-icon" />
              导出库
            </button>
            {!readOnly && (
              <label
                className={`btn btn-ghost lab-label${libraryReady ? "" : " is-disabled"}`}
                aria-disabled={!libraryReady}
                title={libraryReady ? "导入外部材料库（支持合并或整库替换）" : LIBRARY_NOT_READY_REASON}
              >
                <Upload size={13} className="lab-icon" />
                导入
                <input type="file" accept=".json,application/json" onChange={handleImportFile} disabled={!libraryReady} className="lab-field" />
              </label>
            )}
          </div>
        </div>
      </div>

      <CalibrationWizard
        wizard={wizard}
        onWizardChange={updateWizard}
        material={selectedMaterial}
        thickness={selectedThickness}
        readOnly={readOnly}
        onPrepareMatrix={prepareWizardMatrix}
        onGeneratePattern={testBurn.generateWizardPattern}
        patternPreview={testBurn.matrixPreview}
        patternStale={testBurn.matrixStale}
        busy={testBurn.matrixBusy}
        running={testBurn.isMatrixRunning}
        onSend={() => void testBurn.handleSendMatrix()}
        connectionForm={machine.form}
        startCollapsed={phone}
      />

      {/* 三栏：材料库表格、材料参数、校准矩阵（技术书 §9.5.5 B） */}
      <div className="ob-lab">
        {/* Left Column: Material Tree */}
        <LabLibraryPanel
          materials={materials}
          filteredMaterials={filteredMaterials}
          searchQuery={searchQuery}
          setSearchQuery={setSearchQuery}
          readOnly={readOnly}
          selectedMaterial={selectedMaterial}
          selectedThickness={selectedThickness}
          handleSelectMaterialAndThick={handleSelectMaterialAndThick}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
          libraryReady={libraryReady}
          loadFailed={Boolean(loadError)}
        />

        {/* Middle Column: Parameter Editor */}
        <LabParamsPanel
          materials={materials}
          readOnly={readOnly}
          selectedMaterial={selectedMaterial}
          selectedThickness={selectedThickness}
          currentMatThicknesses={currentMatThicknesses}
          hasSavedCell={cell.hasSavedCell}
          isDirty={cell.dirty}
          handleResetParams={cell.reset}
          editorStatus={cell.status}
          activeMode={activeMode}
          handleModeChange={handleModeChange}
          handleDeleteCurrentThickness={() => void cell.deleteCurrentThickness()}
          handleSaveParams={(toSurface) => void cell.saveParams(toSurface)}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
          minPower={cell.minPower}
          setMinPower={cell.setMinPower}
          maxPower={cell.maxPower}
          setMaxPower={cell.setMaxPower}
          feedRate={cell.feedRate}
          setFeedRate={cell.setFeedRate}
          travelRate={cell.travelRate}
          setTravelRate={cell.setTravelRate}
          passes={cell.passes}
          setPasses={cell.setPasses}
          pixelSize={cell.pixelSize}
          setPixelSize={cell.setPixelSize}
          threshold={cell.threshold}
          setThreshold={cell.setThreshold}
          aliases={cell.aliases}
          setAliases={cell.setAliases}
          entryTitle={cell.entryTitle}
          setEntryTitle={cell.setEntryTitle}
          notes={cell.notes}
          setNotes={cell.setNotes}
          registeredMachine={machine.registeredMachine}
          clearingMode={cell.clearingMode}
          onClearMachineParam={(mode) => void cell.clearMachine(mode)}
          libraryReady={libraryReady}
        />

        {/* Right Column: Calibration Grid Matrix */}
        <div className="hud-card ob-card lab-row-4" id="lab-matrix-card">
          <FoldHeader id="lab-matrix" title="校准矩阵" />
          <LabMatrixSettings
            selectedMaterial={selectedMaterial}
            selectedThickness={selectedThickness}
            matrixMode={testBurn.matrixMode}
            matrixModeInfo={matrixModeInfo}
            changeMatrixMode={testBurn.changeMatrixMode}
            matrixStatus={testBurn.matrixStatus}
            matrixPowerMin={testBurn.matrixPowerMin}
            setMatrixPowerMin={testBurn.setMatrixPowerMin}
            matrixPowerMax={testBurn.matrixPowerMax}
            setMatrixPowerMax={testBurn.setMatrixPowerMax}
            matrixSpeedMin={testBurn.matrixSpeedMin}
            setMatrixSpeedMin={testBurn.setMatrixSpeedMin}
            matrixSpeedMax={testBurn.matrixSpeedMax}
            setMatrixSpeedMax={testBurn.setMatrixSpeedMax}
            matrixRows={testBurn.matrixRows}
            setMatrixRows={testBurn.setMatrixRows}
            matrixCols={testBurn.matrixCols}
            setMatrixCols={testBurn.setMatrixCols}
            matrixTestType={testBurn.matrixTestType}
            setMatrixTestType={testBurn.setMatrixTestType}
            matrixIntervalMin={testBurn.matrixIntervalMin}
            setMatrixIntervalMin={testBurn.setMatrixIntervalMin}
            matrixIntervalMax={testBurn.matrixIntervalMax}
            setMatrixIntervalMax={testBurn.setMatrixIntervalMax}
            matrixIntervalCount={testBurn.matrixIntervalCount}
            setMatrixIntervalCount={testBurn.setMatrixIntervalCount}
            matrixXAxis={testBurn.matrixXAxis}
            setMatrixXAxis={testBurn.setMatrixXAxis}
            matrixYAxis={testBurn.matrixYAxis}
            setMatrixYAxis={testBurn.setMatrixYAxis}
            matrixPassesMin={testBurn.matrixPassesMin}
            setMatrixPassesMin={testBurn.setMatrixPassesMin}
            matrixPassesMax={testBurn.matrixPassesMax}
            setMatrixPassesMax={testBurn.setMatrixPassesMax}
            matrixLabels={testBurn.matrixLabels}
            setMatrixLabels={testBurn.setMatrixLabels}
            matrixLaserClass={testBurn.matrixLaserClass}
            onChangeLaserClass={testBurn.handleChangeLaserClass}
            workspaceLimits={effectiveWorkspaceLimits}
          />

          {/* Device Connection Summary（与全站共用统一设备连接弹窗） */}
          <LabConnectionBar
            connectionForm={machine.form}
            connectionStatus={connectionStatus}
            onOpenConnection={onOpenConnection}
            disabled={testBurn.matrixBusy || testBurn.isMatrixRunning}
          />

          <div className="lab-action-bar">
            <button
              type="button"
              className={`btn ${!testBurn.matrixId || testBurn.matrixStale ? "btn-hud-primary" : "btn-ghost"}`}
              onClick={() => void testBurn.handleGenerateMatrix()}
              disabled={testBurn.matrixBusy || testBurn.isMatrixRunning || !selectedMaterial}
            >
              <Grid size={13} className="lab-icon" />
              {testBurn.matrixTestType === "card"
                ? testBurn.matrixId && testBurn.matrixStale ? "重新生成测试卡" : "生成测试卡"
                : testBurn.matrixId && testBurn.matrixStale ? "重新生成矩阵" : "生成矩阵"}
            </button>
            {testBurn.matrixPreview && !testBurn.matrixStale && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => void testBurn.handleExportMatrixGcode()}
                disabled={testBurn.matrixBusy || testBurn.isMatrixRunning}
                title="导出标定矩阵 G-code（可在数字孪生页离线仿真预览）"
              >
                <Download size={13} className="lab-icon" />
                导出刀路
              </button>
            )}
            {(() => {
              const externalBusy = isExternalMachineBusy(connectionStatus, testBurn.isMatrixRunning);
              const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
              return (
                <button
                  type="button"
                  className={`btn ${testBurn.matrixId && !testBurn.matrixStale && !testBurn.isMatrixRunning && !externalBusy ? "btn-hud-fire" : "btn-ghost"}`}
                  onClick={() => void testBurn.handleSendMatrix()}
                  disabled={testBurn.matrixBusy || testBurn.isMatrixRunning || externalBusy || !testBurn.matrixId || testBurn.matrixStale}
                  title={
                    externalBusy
                      ? externalReason
                      : !testBurn.matrixId
                        ? testBurn.matrixTestType === "card"
                          ? "请先点击「生成测试卡」生成综合测试卡刀路"
                          : "请先点击「生成矩阵」生成标定刀路"
                        : testBurn.matrixStale
                          ? testBurn.matrixTestType === "card"
                            ? "标定条件已修改，请先点击「重新生成测试卡」"
                            : "标定条件已修改，请先点击「重新生成矩阵」"
                          : undefined
                  }
                >
                  <Send size={13} className="lab-icon" />
                  {testBurn.isMatrixRunning ? "正在下发测试…" : externalBusy ? "激光机运行中" : "发送测试"}
                </button>
              );
            })()}
            {testBurn.isMatrixRunning && (
              <button
                type="button"
                className="btn btn-danger"
                data-estop
                onClick={testBurn.handleStopMatrix}
              >
                <Square size={13} className="lab-icon" />
                停止测试
              </button>
            )}
          </div>

          {testBurn.matrixStale && (
            <div className="lab-stale-note" role="status">
              标定条件已修改，当前网格仍是上一版预览；请先点击「{testBurn.matrixTestType === "card" ? "重新生成测试卡" : "重新生成矩阵"}」后再发送测试。
            </div>
          )}

          {/* Matrix interactive preview grid */}
          <LabMatrixGrid
            matrixPreview={testBurn.matrixPreview}
            matrixCols={testBurn.matrixCols}
            readOnly={readOnly}
            selectedMaterial={selectedMaterial}
            selectedThickness={selectedThickness}
            selectedCellNum={testBurn.selectedCellNum}
            handleSaveBestCell={(idx) => void testBurn.handleSaveBestCell(idx)}
            matrixSendState={testBurn.matrixSendState}
            savingCell={testBurn.savingCell}
            testType={testBurn.matrixTestType}
          />
        </div>
      </div>

      {/* Material Add / Edit / Delete Modal */}
      <MaterialModal
        visible={showMaterialModal && !readOnly}
        initialData={materialModalData}
        connectedMachine={machine.connectedMachineForModal}
        onClose={() => setShowMaterialModal(false)}
        onSaved={(saved) => {
          setShowMaterialModal(false);
          if (Array.isArray(saved?.machines)) {
            machine.setMachines({ machines: saved.machines });
          } else {
            void machine.refreshMachines();
          }
          const nextName = saved?.name || materialModalData?.name || selectedMaterial;
          void loadBootstrap({ material: nextName });
        }}
        onDeleted={() => {
          setShowMaterialModal(false);
          void loadBootstrap();
          void machine.refreshMachines();
        }}
      />

      <MaterialSaveTargetModal
        visible={Boolean(saveTargetPrompt)}
        title={saveTargetPrompt?.title}
        subtitle={saveTargetPrompt?.subtitle}
        options={saveTargetPrompt?.options || []}
        defaultChoice={saveTargetPrompt?.defaultChoice || ""}
        onCancel={() => finishSaveTarget(null)}
        onConfirm={(choice) => finishSaveTarget(choice)}
      />
    </div>
  );
}
