import React, { useEffect, useMemo, useRef, useState } from "react";
import { Camera, Check, Download, History, Move, SlidersHorizontal, Square } from "lucide-react";
import { writeLocalSafe } from "../../components/material-lab/labStorage.js";
import { formatWorkspaceLimitsLabel } from "../../shared/device/deviceConnection.js";
import { defaultSelectCellSaveTarget } from "../../shared/materials/machineMaterials.js";
import {
  LASER_CLASS_OPTIONS,
  axisOptionsForMode,
  isSurfaceKey,
  laserClassLabel,
  modeOptionsForThickness,
  percentToPowerScale,
  powerScaleToPercent,
  swapMatrixAxis,
  thicknessChipLabel,
} from "./materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  ProgressBar,
  Row,
  Segmented,
  Sheet,
  Stepper,
  Steps,
  Swatch,
  Switch,
  Tile,
  Warn,
} from "../../ui/index.js";
import { CardReadPanel } from "./CardReadPanel.jsx";
import { TestBurnBoard } from "./TestBurnBoard.jsx";
import { formatSavedTestBurnOutcome, sortedThicknessKeys } from "./materialHelpers.js";
import { useCardReading } from "./useCardReading.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import { useTestBurn } from "./useTestBurn.js";
import "./materials.css";

const STEP_TITLES = ["放好材料", "正在试刻", "挑最好看的一格", "存好了"];

/**
 * 试刻四步弹层（对标原型 test.html）：
 * - 默认用能拍照的综合测试卡（card）；
 * - 支持由外壳传入共享 `testBurn`（`useTestBurn`），也支持内部托管并通过 sessionStorage 接续正在刻的那块；
 * - 第 1 步「开始试刻」先生成拿后端真尺寸与真用时，再弹完整确认框；确认框开着改参或按急停均拦截；
 * - 第 2 步「停止」直接发 0x18 急停（带 `data-estop`），不退回第 1 步，等后端落定终态；
 * - 第 3 步支持拍照自动读卡、手动点选格子（方向与实物一致、编号不变、写回记录里的材料和厚度）与“读以前的卡”；
 * - 第 4 步如实列本次实际更新了哪几项。
 */
function TestBurnSheetView({
  open = false,
  onClose = null,
  purpose = "raster",
  connectionStatus = null,
  onOpenJog = null,
  onOpenConnection = null,
  onUseMaterial = null,
  onSelectionChange = null,
  testBurn,
  library,
  machine,
  setSelectedMaterial,
  setSelectedThickness,
  materialNames,
  activeMaterial,
  thicknessKeys,
  activeThickness,
}) {
  const {
    running: burnRunning,
    matrixId: burnMatrixId,
    changeMatrixMode: burnChangeMode,
    setMatrixTestType: burnSetTestType,
  } = testBurn;

  // 同步外部传入的 purpose 到未在刻时的测试类型/模式
  const syncedPurposeRef = useRef("");
  useEffect(() => {
    if (!open || burnRunning) return;
    const key = `${purpose}|${activeThickness}`;
    if (syncedPurposeRef.current === key) return;
    syncedPurposeRef.current = key;
    if (purpose === "interval") {
      burnChangeMode("raster");
      burnSetTestType("interval");
    } else if (purpose === "outline") {
      burnChangeMode("outline");
    } else if (purpose === "cut" && !isSurfaceKey(activeThickness)) {
      burnChangeMode("cut");
    } else {
      burnChangeMode("raster");
      if (!burnMatrixId) {
        burnSetTestType("card");
      }
    }
  }, [open, purpose, activeThickness, burnRunning, burnMatrixId, burnChangeMode, burnSetTestType]);

  const [stepOverride, setStepOverride] = useState(null); // null | 0 | 2 | 3
  const [pickedCellIndex, setPickedCellIndex] = useState(null);
  const [manualSaveTo, setManualSaveTo] = useState("");
  const [historyMode, setHistoryMode] = useState(false);
  const [matPickerOpen, setMatPickerOpen] = useState(false);
  const [savedSummary, setSavedSummary] = useState(null);
  const photoInputRef = useRef(null);

  const isRunning = testBurn.running;
  const sendStatus = testBurn.matrixSendState?.status || "";
  const isCompleted = Boolean(testBurn.matrixId && sendStatus === "completed");
  const isStoppedOrFailed = Boolean(testBurn.matrixId && (sendStatus === "cancelled" || sendStatus === "failed"));

  // 计算当前所在步骤：运行中强制落在第 2 步（1）；完成后自动落到第 3 步（2）除非用户已保存进第 4 步（3）
  const step = useMemo(() => {
    if (isRunning) return 1;
    if (stepOverride === 3 && savedSummary) return 3;
    if (historyMode) return 2;
    if (stepOverride === 2 && testBurn.matrixPreview) return 2;
    if (isCompleted && stepOverride !== 0) return 2;
    return 0;
  }, [isRunning, stepOverride, savedSummary, historyMode, testBurn.matrixPreview, isCompleted]);

  // 拍照读卡 hook：第 3 步普通模式绑定当前试刻卡 ID；历史卡模式开放下拉列表
  const activeCardIdForRead = historyMode
    ? ""
    : testBurn.matrixPreview?.test_type === "card"
      ? testBurn.matrixId
      : "";
  const cardRead = useCardReading({
    connectionStatus,
    calibrationId: activeCardIdForRead,
    cardRecord: historyMode ? null : testBurn.matrixPreview,
    autoLoadList: open && historyMode,
  });

  // 默认选格保存位置跟随当前记录类型（测试卡默认机器，矩阵/线距默认通用）
  const effectiveManualSaveTo = manualSaveTo || defaultSelectCellSaveTarget(testBurn.matrixPreview);
  const recordPreview = historyMode ? cardRead.card : testBurn.matrixPreview;
  const recordMaterial = recordPreview?.material || activeMaterial;
  const recordThickness = recordPreview?.surface_entry
    ? "surface"
    : String(recordPreview?.thickness_mm ?? activeThickness);
  const isCardTest = (testBurn.matrixPreview?.test_type || testBurn.matrixTestType) === "card";

  const progressPct = useMemo(() => {
    const sent = Number(testBurn.matrixSendState?.lines_sent) || 0;
    const total = Number(testBurn.matrixSendState?.total_lines) || 0;
    if (total <= 0) return 0;
    return Math.min(100, Math.max(0, Math.round((sent / total) * 100)));
  }, [testBurn.matrixSendState]);

  const externalBusy = isExternalMachineBusy(connectionStatus, isRunning);
  const externalBusyReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";

  const handleStartBurn = async () => {
    setSavedSummary(null);
    setStepOverride(null);
    if (!testBurn.matrixId || testBurn.stale) {
      await testBurn.generateAndSend({ material: activeMaterial, thickness: activeThickness });
    } else {
      await testBurn.confirmAndSend({ structuredDialog: true });
    }
  };

  const handlePhotoFileChange = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    await cardRead.readPhoto(file);
  };

  const handleManualSaveCell = async () => {
    if (pickedCellIndex == null) return;
    const targetRecord = testBurn.matrixPreview;
    const saveTo = machine.registeredMachine && machine.target
      ? effectiveManualSaveTo
      : "library";
    const res = await testBurn.saveBestCell(pickedCellIndex, {
      saveTo,
      record: targetRecord,
    });
    if (res?.ok) {
      const modeName = res.testType === "interval"
        ? "涂满线距"
        : res.mode === "cut"
          ? "切断"
          : res.mode === "outline"
            ? "描边"
            : "涂满";
      const cell = res.cell || {};
      const paramsLine = cell.power != null && cell.speed != null
        ? `${powerScaleToPercent(cell.power)}% · ${cell.speed}`
        : cell.line_interval_mm != null
          ? `线距 ${cell.line_interval_mm} mm`
          : "";
      setSavedSummary(
        formatSavedTestBurnOutcome({
          material: res.material,
          thickness: res.thickness,
          updatedModes: [modeName],
          saveTo: res.saveTo,
          machineName: res.machineLabel,
          paramsLine,
        }),
      );
      testBurn.clearActiveSession();
      setStepOverride(3);
    }
  };

  const handleCardReadSaved = ({ results, effective, machineName }) => {
    const updatedModes = [];
    let syncedLibrary = false;
    for (const item of results || []) {
      if (!item?.ok) continue;
      if (item.key === "raster") {
        updatedModes.push("涂满");
        if (item.syncedLibrary) syncedLibrary = true;
      } else if (item.key === "photo") {
        updatedModes.push("照片");
      }
    }
    const primaryRec = effective?.raster || effective?.photo;
    const paramsLine = primaryRec
      ? `${primaryRec.power_percent ?? powerScaleToPercent(primaryRec.laser_max_power)}% · ${primaryRec.feed_rate}`
      : "";
    setSavedSummary(
      formatSavedTestBurnOutcome({
        material: recordMaterial,
        thickness: recordThickness,
        updatedModes,
        saveTo: "machine",
        machineName,
        syncedLibrary,
        paramsLine,
      }),
    );
    testBurn.clearActiveSession();
    setStepOverride(3);
  };

  const handleClose = (reason) => {
    setHistoryMode(false);
    if (step === 3) {
      setStepOverride(null);
      setSavedSummary(null);
    }
    onClose?.(reason);
  };

  const handleFinishUse = () => {
    if (recordMaterial) writeLocalSafe("laser-forge-mat", recordMaterial);
    if (recordThickness) writeLocalSafe("laser-forge-thick", recordThickness);
    setStepOverride(null);
    setSavedSummary(null);
    onUseMaterial?.({ material: recordMaterial, thickness: recordThickness });
    onClose?.("use");
  };

  const renderFooter = () => {
    if (step === 0) {
      return (
        <div className="m-mat-sheet-foot-wide">
          <Button
            variant="pri"
            busy={testBurn.matrixBusy}
            disabled={externalBusy || !activeMaterial}
            onClick={() => void handleStartBurn()}
            data-testid="test-burn-start-btn"
          >
            {externalBusy
              ? "机器正在运行"
              : testBurn.matrixId && !testBurn.stale
                ? "确认并开始试刻"
                : "开始试刻"}
          </Button>
        </div>
      );
    }
    if (step === 1) {
      return (
        <div className="m-mat-sheet-foot-wide">
          <Button variant="sec" onClick={() => handleClose("minimize")} data-testid="test-burn-minimize-btn">
            先收起
          </Button>
          <Button
            variant="danger"
            icon={<Square aria-hidden="true" />}
            data-estop="true"
            aria-label="立即停止（急停 0x18）"
            onClick={testBurn.stop}
            data-testid="test-burn-stop-btn"
          >
            立即停止
          </Button>
        </div>
      );
    }
    if (step === 2) {
      if (historyMode) {
        return (
          <div className="m-mat-sheet-foot-wide">
            <Button variant="sec" onClick={() => setHistoryMode(false)}>
              返回本次试刻
            </Button>
          </div>
        );
      }
      return (
        <div className="m-mat-sheet-foot-wide">
          <Button
            variant="sec"
            onClick={() => setStepOverride(0)}
            data-testid="test-burn-back-step0"
          >
            重新设置
          </Button>
          <Button
            variant="pri"
            busy={testBurn.savingCell}
            disabled={pickedCellIndex == null || library.readOnly}
            onClick={() => void handleManualSaveCell()}
            data-testid="test-burn-save-cell-btn"
          >
            就用选中的这格
          </Button>
        </div>
      );
    }
    return (
      <div className="m-mat-sheet-foot-wide">
        <Button variant="sec" onClick={() => handleClose("done")} data-testid="test-burn-done-close">
          完成
        </Button>
        <Button variant="pri" onClick={handleFinishUse} data-testid="test-burn-done-use">
          去刻东西
        </Button>
      </div>
    );
  };

  return (
    <Sheet
      open={open}
      onClose={handleClose}
      title={STEP_TITLES[step]}
      size="sm"
      closeLabel={step === 1 ? "收起" : step === 3 ? "" : "取消"}
      headerRight={<Steps total={4} current={step} label="试刻步骤" />}
      data-testid="test-burn-sheet"
      data-test-step={step}
      footer={renderFooter()}
    >
      <div className="m-mat-stack">
        {testBurn.matrixStatus && step !== 3 ? (
          <Warn
            tone={
              testBurn.matrixSendState?.connectionLost || isStoppedOrFailed || testBurn.matrixStatus.includes("失败")
                ? "error"
                : "info"
            }
            data-testid="test-burn-status"
          >
            {testBurn.matrixStatus}
          </Warn>
        ) : null}

        {externalBusy && step === 0 ? (
          <Warn tone="warn">{externalBusyReason}</Warn>
        ) : null}

        {/* 第 1 步：放好材料 */}
        {step === 0 ? (
          <>
            <TestBurnBoard
              material={activeMaterial}
              preview={testBurn.matrixPreview}
              testType={testBurn.matrixTestType}
              rows={testBurn.matrixRows}
              cols={testBurn.matrixCols}
              intervalCount={testBurn.matrixIntervalCount}
              mode="prepare"
              estimateDims={testBurn.estimate}
              stale={testBurn.stale}
            />

            <Group
              note={
                testBurn.matrixPreview?.width_mm && testBurn.matrixPreview?.height_mm
                  ? `需要至少 ${Number(testBurn.matrixPreview.width_mm).toFixed(0)} × ${Number(testBurn.matrixPreview.height_mm).toFixed(0)} mm 的边角料；以当前激光头位置为左下角。`
                  : `按当前设置估算约 ${testBurn.estimate.widthMm} × ${testBurn.estimate.heightMm} mm，点击「开始试刻」先生成并显示准确尺寸与用时。`
              }
            >
              <Row
                swatch={<Swatch image={materialLook(activeMaterial).swatch} />}
                title={activeMaterial}
                subtitle={`厚度 ${thicknessChipLabel(activeThickness)}`}
                value={materialNames.length > 1 || thicknessKeys.length > 1 ? (matPickerOpen ? "收起" : "换材料") : undefined}
                chevron={materialNames.length > 1 || thicknessKeys.length > 1}
                onClick={
                  materialNames.length > 1 || thicknessKeys.length > 1
                    ? () => setMatPickerOpen((prev) => !prev)
                    : undefined
                }
                data-testid="test-burn-material-row"
              />
              {matPickerOpen && (materialNames.length > 1 || thicknessKeys.length > 1) ? (
                <CardBlock className="m-mat-stack">
                  {materialNames.length > 1 ? (
                    <div className="m-mat-inline-actions">
                      {materialNames.slice(0, 8).map((mat) => (
                        <Button
                          key={mat}
                          variant={mat === activeMaterial ? "pri" : "sec"}
                          size="sm"
                          onClick={() => {
                            setSelectedMaterial(mat);
                            const nextKeys = sortedThicknessKeys(library.materials?.[mat]);
                            const nextThick = nextKeys.length > 0 ? nextKeys[0] : activeThickness;
                            if (nextKeys.length > 0) setSelectedThickness(nextThick);
                            onSelectionChange?.({ material: mat, thickness: nextThick });
                          }}
                        >
                          {mat}
                        </Button>
                      ))}
                    </div>
                  ) : null}
                  {thicknessKeys.length > 1 ? (
                    <Segmented
                      size="sm"
                      label="试刻厚度"
                      value={activeThickness}
                      onChange={(val) => {
                        setSelectedThickness(val);
                        onSelectionChange?.({ material: activeMaterial, thickness: val });
                      }}
                      options={thicknessKeys.map((k) => ({
                        value: k,
                        label: isSurfaceKey(k) ? "表面" : `${k} mm`,
                      }))}
                    />
                  ) : null}
                </CardBlock>
              ) : null}

              {testBurn.matrixTestType === "card" ? (
                <Row
                  title="激光头功率档"
                  subtitle={laserClassLabel(testBurn.laserClass)}
                  trailing={
                    <Segmented
                      size="sm"
                      label="激光器类型"
                      value={testBurn.laserClass}
                      onChange={testBurn.setLaserClass}
                      options={LASER_CLASS_OPTIONS.map((opt) => ({
                        value: opt.id,
                        label: opt.id === "diode_low" ? "5–10W" : opt.id === "diode_high" ? "20W+" : "CO2",
                      }))}
                      data-testid="test-burn-laser-class"
                    />
                  }
                />
              ) : null}

              <Row
                tile={<Tile tone="indigo" icon={<Move />} />}
                title={machine.connected ? "移动激光头" : "先连接雕刻机"}
                subtitle={
                  machine.connected
                    ? "把激光头移到边角料的左下角"
                    : "连上机器后才能移动激光头与开始试刻"
                }
                chevron
                onClick={() => {
                  if (machine.connected && onOpenJog) onOpenJog();
                  else onOpenConnection?.();
                }}
                data-testid="test-burn-jog-or-connect"
              />
            </Group>

            {/* 折叠“更多”：完整承接原型没画的现有能力 */}
            <Group>
              <Disclosure
                title="更多：测试类型、自定义轴、导出刀路与以前的卡"
                summary={
                  testBurn.matrixTestType === "card"
                    ? "综合测试卡"
                    : testBurn.matrixTestType === "interval"
                      ? "线距测试"
                      : "参数网格"
                }
                data-testid="test-burn-more"
              >
                <div className="m-mat-stack">
                  <Segmented
                    size="sm"
                    label="测试类型"
                    value={testBurn.matrixTestType}
                    onChange={(val) => {
                      if (val === "card" || val === "interval") testBurn.changeMatrixMode("raster");
                      testBurn.setMatrixTestType(val);
                    }}
                    options={[
                      { value: "card", label: "综合测试卡" },
                      { value: "matrix", label: "参数网格" },
                      { value: "interval", label: "线距测试" },
                    ]}
                    data-testid="test-burn-type-seg"
                  />

                  {testBurn.matrixTestType === "matrix" ? (
                    <>
                      <Segmented
                        size="sm"
                        label="标定用途"
                        value={testBurn.matrixMode}
                        onChange={testBurn.changeMatrixMode}
                        options={modeOptionsForThickness(activeThickness).map((m) => ({
                          value: m.id,
                          label: m.id === "raster" ? "涂满" : m.id === "outline" ? "描边" : "切断",
                        }))}
                      />
                      <div className="m-mat-grid2">
                        <Segmented
                          size="sm"
                          label="列参数"
                          value={testBurn.matrixXAxis}
                          onChange={(val) => {
                            const next = swapMatrixAxis(testBurn.matrixXAxis, testBurn.matrixYAxis, "x", val);
                            testBurn.setMatrixXAxis(next.xAxis);
                            if (next.yAxis !== testBurn.matrixYAxis) testBurn.setMatrixYAxis(next.yAxis);
                          }}
                          options={axisOptionsForMode(testBurn.matrixMode).map((a) => ({
                            value: a.id,
                            label: a.label,
                          }))}
                        />
                        <Segmented
                          size="sm"
                          label="行参数"
                          value={testBurn.matrixYAxis}
                          onChange={(val) => {
                            const next = swapMatrixAxis(testBurn.matrixXAxis, testBurn.matrixYAxis, "y", val);
                            testBurn.setMatrixYAxis(next.yAxis);
                            if (next.xAxis !== testBurn.matrixXAxis) testBurn.setMatrixXAxis(next.xAxis);
                          }}
                          options={axisOptionsForMode(testBurn.matrixMode).map((a) => ({
                            value: a.id,
                            label: a.label,
                          }))}
                        />
                      </div>
                      {(testBurn.matrixXAxis === "power" || testBurn.matrixYAxis === "power") ? (
                        <div className="m-mat-grid2">
                          <Field
                            label="最小功率"
                            type="number"
                            unit="%"
                            value={String(powerScaleToPercent(testBurn.matrixPowerMin))}
                            onChange={(v) => {
                              const s = percentToPowerScale(v);
                              if (Number.isFinite(s)) testBurn.setMatrixPowerMin(s);
                            }}
                          />
                          <Field
                            label="最大功率"
                            type="number"
                            unit="%"
                            value={String(powerScaleToPercent(testBurn.matrixPowerMax))}
                            onChange={(v) => {
                              const s = percentToPowerScale(v);
                              if (Number.isFinite(s)) testBurn.setMatrixPowerMax(s);
                            }}
                          />
                        </div>
                      ) : null}
                      {(testBurn.matrixXAxis === "speed" || testBurn.matrixYAxis === "speed") ? (
                        <div className="m-mat-grid2">
                          <Field
                            label="最小速度"
                            type="number"
                            unit="mm/min"
                            value={String(testBurn.matrixSpeedMin)}
                            onChange={(v) => testBurn.setMatrixSpeedMin(Number(v))}
                          />
                          <Field
                            label="最大速度"
                            type="number"
                            unit="mm/min"
                            value={String(testBurn.matrixSpeedMax)}
                            onChange={(v) => testBurn.setMatrixSpeedMax(Number(v))}
                          />
                        </div>
                      ) : null}
                      {(testBurn.matrixXAxis === "passes" || testBurn.matrixYAxis === "passes") ? (
                        <div className="m-mat-grid2">
                          <Stepper
                            label="最少遍数"
                            value={testBurn.matrixPassesMin}
                            onChange={testBurn.setMatrixPassesMin}
                            min={1}
                            max={10}
                            unit="遍"
                          />
                          <Stepper
                            label="最多遍数"
                            value={testBurn.matrixPassesMax}
                            onChange={testBurn.setMatrixPassesMax}
                            min={1}
                            max={10}
                            unit="遍"
                          />
                        </div>
                      ) : null}
                    </>
                  ) : null}

                  {testBurn.matrixTestType === "interval" || testBurn.matrixXAxis === "interval" || testBurn.matrixYAxis === "interval" ? (
                    <div className="m-mat-grid2">
                      <Field
                        label="起始线距"
                        type="number"
                        unit="mm"
                        value={String(testBurn.matrixIntervalMin)}
                        onChange={(v) => testBurn.setMatrixIntervalMin(Number(v))}
                      />
                      <Field
                        label="结束线距"
                        type="number"
                        unit="mm"
                        value={String(testBurn.matrixIntervalMax)}
                        onChange={(v) => testBurn.setMatrixIntervalMax(Number(v))}
                      />
                    </div>
                  ) : null}

                  {testBurn.matrixTestType === "interval" ? (
                    <Row
                      title="测试方块数"
                      trailing={
                        <Stepper
                          label="线距方块数"
                          value={testBurn.matrixIntervalCount}
                          onChange={testBurn.setMatrixIntervalCount}
                          min={2}
                          max={20}
                          unit="块"
                        />
                      }
                    />
                  ) : (
                    <div className="m-mat-grid2">
                      <Stepper
                        label="行数"
                        value={testBurn.matrixRows}
                        onChange={testBurn.setMatrixRows}
                        min={1}
                        max={25}
                        unit="行"
                      />
                      <Stepper
                        label="列数"
                        value={testBurn.matrixCols}
                        onChange={testBurn.setMatrixCols}
                        min={1}
                        max={25}
                        unit="列"
                      />
                    </div>
                  )}

                  <Row
                    title="刻行列标注"
                    subtitle={`当前幅面：${formatWorkspaceLimitsLabel(machine.limits)} mm`}
                    trailing={
                      <Switch
                        label="刻行列标注"
                        checked={testBurn.matrixLabels}
                        onChange={testBurn.setMatrixLabels}
                      />
                    }
                  />

                  <div className="m-mat-inline-actions">
                    <Button
                      variant="sec"
                      size="sm"
                      icon={<SlidersHorizontal aria-hidden="true" />}
                      busy={testBurn.matrixBusy}
                      onClick={() => void testBurn.generate({ material: activeMaterial, thickness: activeThickness })}
                      data-testid="test-burn-preview-only-btn"
                    >
                      先生成预览
                    </Button>
                    {testBurn.matrixPreview && !testBurn.stale ? (
                      <Button
                        variant="sec"
                        size="sm"
                        icon={<Download aria-hidden="true" />}
                        onClick={() => void testBurn.exportGcode()}
                        data-testid="test-burn-export-gcode-btn"
                      >
                        导出测试刀路
                      </Button>
                    ) : null}
                    {testBurn.matrixPreview && !testBurn.stale ? (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => setStepOverride(2)}
                        data-testid="test-burn-goto-pick-btn"
                      >
                        直接去选格 / 读卡
                      </Button>
                    ) : null}
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={<History aria-hidden="true" />}
                      onClick={() => {
                        setHistoryMode(true);
                        void cardRead.loadCalibrations();
                      }}
                      data-testid="test-burn-history-cards-btn"
                    >
                      读以前刻过的卡
                    </Button>
                  </div>
                </div>
              </Disclosure>
            </Group>
          </>
        ) : null}

        {/* 第 2 步：正在试刻 */}
        {step === 1 ? (
          <>
            <TestBurnBoard
              material={recordMaterial}
              preview={testBurn.matrixPreview}
              testType={testBurn.matrixPreview?.test_type || testBurn.matrixTestType}
              rows={testBurn.matrixPreview?.rows || testBurn.matrixRows}
              cols={testBurn.matrixPreview?.columns || testBurn.matrixCols}
              mode="run"
              progressPct={progressPct}
            />
            <div className="m-test-prg">
              <b className="m-test-prg-pct m-num" data-testid="test-burn-progress-pct">
                {testBurn.matrixSendState?.connectionLost ? "状态未知" : `${progressPct}%`}
              </b>
              <span className="m-test-prg-sub m-num">
                {testBurn.matrixSendState?.lines_sent || 0} / {testBurn.matrixSendState?.total_lines || 0} 行
              </span>
            </div>
            <ProgressBar
              value={progressPct}
              indeterminate={Boolean(testBurn.matrixSendState?.connectionLost || !(testBurn.matrixSendState?.total_lines > 0))}
              status={testBurn.matrixSendState?.connectionLost ? "paused" : "active"}
              label="试刻进度"
            />
            {testBurn.matrixSendState?.connectionLost ? (
              <Warn tone="warn" title="暂时查询不到机器状态">
                机器可能仍在雕刻，请到设备旁确认，不要重复发送；需要立刻停机请按右上角或下方急停。
              </Warn>
            ) : (
              <p className="m-mat-inline-note">
                收起后会在后台继续刻；点「立即停止」会马上停机，不需要再确认，软件停止不等于断电。
              </p>
            )}
          </>
        ) : null}

        {/* 第 3 步：挑最好看的一格（拍照自动读 + 我自己挑 + 以前的卡） */}
        {step === 2 ? (
          historyMode ? (
            <>
              <Group>
                <Row
                  tile={<Tile tone="orange" icon={<Camera />} />}
                  title="给选中的历史卡拍照读数"
                  subtitle="正上方拍、整张卡进画面、避开反光"
                  trailing={
                    <>
                      <Button
                        variant="pri"
                        size="sm"
                        disabled={!cardRead.selectedCardId || cardRead.busy || cardRead.saving}
                        onClick={() => photoInputRef.current?.click()}
                      >
                        选照片
                      </Button>
                      <input
                        ref={photoInputRef}
                        type="file"
                        accept="image/jpeg,image/png"
                        capture={cardRead.touchCamera ? "environment" : undefined}
                        onChange={handlePhotoFileChange}
                        className="m-mat-hidden-file"
                      />
                    </>
                  }
                />
              </Group>
              <CardReadPanel
                cardRead={cardRead}
                showHistoryPicker
                onOpenConnection={onOpenConnection}
                onSaveComplete={handleCardReadSaved}
              />
            </>
          ) : (
            <>
              <TestBurnBoard
                material={recordMaterial}
                preview={testBurn.matrixPreview}
                testType={testBurn.matrixPreview?.test_type || testBurn.matrixTestType}
                rows={testBurn.matrixPreview?.rows || testBurn.matrixRows}
                cols={testBurn.matrixPreview?.columns || testBurn.matrixCols}
                mode="pick"
                selectedCellNumber={pickedCellIndex != null ? pickedCellIndex + 1 : null}
                onSelectCell={(idx) => setPickedCellIndex(idx)}
              />

              {isCardTest ? (
                <Group>
                  <Row
                    tile={<Tile tone="orange" icon={<Camera />} />}
                    title="拍张照，自动挑"
                    subtitle={
                      cardRead.reading
                        ? "量好了，请核对下方推荐并点保存"
                        : "正上方拍、整张卡进画面、软件量出每格深浅和灰阶中间调"
                    }
                    trailing={
                      <>
                        <Button
                          variant={cardRead.reading ? "sec" : "pri"}
                          size="sm"
                          busy={cardRead.busy}
                          disabled={!testBurn.matrixId || cardRead.saving}
                          onClick={() => photoInputRef.current?.click()}
                          data-testid="test-burn-photo-btn"
                        >
                          {cardRead.reading ? "重拍" : "拍照"}
                        </Button>
                        <input
                          ref={photoInputRef}
                          type="file"
                          accept="image/jpeg,image/png"
                          capture={cardRead.touchCamera ? "environment" : undefined}
                          onChange={handlePhotoFileChange}
                          className="m-mat-hidden-file"
                          data-testid="test-burn-photo-input"
                        />
                      </>
                    }
                  />
                </Group>
              ) : null}

              {isCardTest && (cardRead.busy || cardRead.error || cardRead.reading) ? (
                <CardReadPanel
                  cardRead={cardRead}
                  showHistoryPicker={false}
                  onOpenConnection={onOpenConnection}
                  onSaveComplete={handleCardReadSaved}
                />
              ) : null}

              <Group
                label="我自己挑"
                note={`选格后会写回本次试刻记录里的「${recordMaterial} · ${thicknessChipLabel(recordThickness)}」，不会误改其他材料。`}
              >
                <Row
                  title="点上面最好看的那一格"
                  subtitle="格子方向和你手里的板子一致，编号不变"
                  value={pickedCellIndex != null ? `第 #${pickedCellIndex + 1} 格` : "还没选"}
                />
                {machine.registeredMachine && machine.target && !library.readOnly ? (
                  <CardBlock>
                    <Segmented
                      size="sm"
                      label="选格存到哪里"
                      value={effectiveManualSaveTo}
                      onChange={setManualSaveTo}
                      options={[
                        { value: "machine", label: "只给这台机器" },
                        { value: "library", label: "通用推荐" },
                        { value: "both", label: "两边都存" },
                      ]}
                      data-testid="test-burn-manual-save-to"
                    />
                  </CardBlock>
                ) : null}
                {library.readOnly ? (
                  <CardBlock>
                    <Warn tone="info">当前为只读连接，请去电脑上保存选中的格子。</Warn>
                  </CardBlock>
                ) : null}
              </Group>
            </>
          )
        ) : null}

        {/* 第 4 步：存好了 */}
        {step === 3 && savedSummary ? (
          <div className="m-test-done" data-testid="test-burn-done">
            <span className="m-test-done-ic" aria-hidden="true">
              <Check />
            </span>
            <b className="m-test-done-title">{savedSummary.headline}</b>
            <p className="m-test-done-desc">{savedSummary.detail}</p>
          </div>
        ) : null}
      </div>
    </Sheet>
  );
}

function useTestBurnSelection({ open, propMaterial, propThickness, library }) {
  const materialNames = useMemo(() => Object.keys(library.materials || {}), [library.materials]);
  const [selectedMaterial, setSelectedMaterial] = useState(propMaterial || "椴木");
  const [selectedThickness, setSelectedThickness] = useState(propThickness || "3");

  // 弹层打开时同步外部传入的材料和厚度（但若已有正在进行的试刻则保持在刻记录）
  useEffect(() => {
    if (!open) return;
    if (propMaterial) setSelectedMaterial(propMaterial);
    if (propThickness) setSelectedThickness(String(propThickness));
  }, [open, propMaterial, propThickness]);

  const activeMaterial = selectedMaterial || materialNames[0] || "椴木";
  const thicknessKeys = useMemo(
    () => sortedThicknessKeys(library.materials?.[activeMaterial]),
    [library.materials, activeMaterial],
  );
  const activeThickness = selectedThickness || thicknessKeys[0] || "3";

  return {
    materialNames,
    setSelectedMaterial,
    setSelectedThickness,
    activeMaterial,
    thicknessKeys,
    activeThickness,
  };
}

function BoundTestBurnSheet({
  open = false,
  material = "",
  thickness = "",
  library,
  machine,
  testBurn,
  ...rest
}) {
  const sel = useTestBurnSelection({
    open,
    propMaterial: material,
    propThickness: thickness,
    library,
  });
  return (
    <TestBurnSheetView
      open={open}
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...sel}
      {...rest}
    />
  );
}

function BoundTestBurnSheetWithEnv({
  open = false,
  connectionStatus = null,
  library: externalLibrary = null,
  machine: externalMachine = null,
  testBurn,
  ...rest
}) {
  const internalMachine = useCurrentMachine(connectionStatus, { autoFetchMachines: !externalMachine });
  const machine = externalMachine || internalMachine;
  const internalLibrary = useMaterialLibrary({
    autoLoad: !externalLibrary && open,
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });
  const library = externalLibrary || internalLibrary;
  return (
    <BoundTestBurnSheet
      open={open}
      connectionStatus={connectionStatus}
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...rest}
    />
  );
}

function StandaloneTestBurnSheet({
  open = false,
  material = "",
  thickness = "",
  purpose = "raster",
  connectionStatus = null,
  dryRunStatus = null,
  onWizardChange = null,
  library: externalLibrary = null,
  machine: externalMachine = null,
  ...rest
}) {
  const internalMachine = useCurrentMachine(connectionStatus, { autoFetchMachines: !externalMachine });
  const machine = externalMachine || internalMachine;
  const internalLibrary = useMaterialLibrary({
    autoLoad: !externalLibrary && open,
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });
  const library = externalLibrary || internalLibrary;
  const sel = useTestBurnSelection({
    open,
    propMaterial: material,
    propThickness: thickness,
    library,
  });
  const testBurn = useTestBurn({
    machine,
    connectionStatus,
    dryRunStatus,
    materials: library.materials,
    material: sel.activeMaterial,
    thickness: sel.activeThickness,
    readOnly: library.readOnly,
    defaultTestType: purpose === "interval" ? "interval" : purpose === "outline" || purpose === "cut" ? "matrix" : "card",
    restoreActive: open,
    active: open,
    onWizardChange,
    onReloadLibrary: library.reload,
  });
  const { matrixId: burnMatrixId, restoreFromStorage: burnRestoreFromStorage } = testBurn;
  const restoredForOpenRef = useRef(false);
  useEffect(() => {
    if (!open) {
      restoredForOpenRef.current = false;
      return;
    }
    if (restoredForOpenRef.current) return;
    restoredForOpenRef.current = true;
    if (!burnMatrixId) {
      void burnRestoreFromStorage();
    }
  }, [open, burnMatrixId, burnRestoreFromStorage]);

  return (
    <TestBurnSheetView
      open={open}
      purpose={purpose}
      connectionStatus={connectionStatus}
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...sel}
      {...rest}
    />
  );
}

/**
 * 试刻四步弹层入口：
 * - 外壳已传入共享 `testBurn` 时绝不再建第二份会注册急停、恢复任务的 `useTestBurn`；
 *   弹层未打开时不挂载内部视图，与 `MakeSheet` 保持同一生命周期边界；
 * - 未传 `testBurn` 的独立调用方才走 `StandaloneTestBurnSheet` 按 `open` 状态自建实例。
 */
export function TestBurnSheet(props) {
  const { open = false, testBurn = null, library = null, machine = null } = props;
  if (testBurn) {
    if (!open) return null;
    if (library && machine) {
      return <BoundTestBurnSheet {...props} open={open} testBurn={testBurn} library={library} machine={machine} />;
    }
    return <BoundTestBurnSheetWithEnv {...props} open={open} testBurn={testBurn} library={library} machine={machine} />;
  }
  if (!open) return null;
  return <StandaloneTestBurnSheet {...props} open={open} />;
}
