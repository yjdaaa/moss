import React, { useEffect, useMemo, useState } from "react";
import { readFillSettings } from "../../shared/materials/fillOptions.js";
import { readFillSettingsWithMachineCalibration } from "../../shared/device/machineProfileSync.js";
import { thicknessesEqual } from "../../shared/materials/materialSelectState.js";
import { isSurfaceKey } from "./materialLabState.js";
import { materialLook } from "../../materials/materialLook.js";
import {
  Button,
  CardBlock,
  Disclosure,
  Field,
  Group,
  LinkButton,
  Row,
  Segmented,
  SplitPaneHeader,
  Swatch,
  Warn,
} from "../../ui/index.js";
import { FineCalibrationSheet } from "./FineCalibrationSheet.jsx";
import { TestBurnSheet } from "./TestBurnSheet.jsx";
import { sortedThicknessKeys } from "./materialHelpers.js";
import { useCurrentMachine } from "./useCurrentMachine.js";
import { useFineCalibration } from "./useFineCalibration.js";
import { useMaterialLibrary } from "./useMaterialLibrary.js";
import { useTestBurn } from "./useTestBurn.js";
import "./materials.css";

/**
 * 「让它刻得更准」页面（对标原型 dev/laser/fix + cal.html，按毛病找，流程为“刻 → 用尺量 → 填数”）：
 * - 颜色太浅/太深 → 试刻弹层（综合测试卡）；
 * - 涂满有缝/发糊 → 试刻弹层（线距测试）；
 * - 边缘发毛像锯齿 → 来回对齐（双向扫描偏移，刻方块量错位填数）；
 * - 涂满两头有黑点 → 两头多走一点（左右块对比过扫描）；
 * - 切下来尺寸偏小 → 切缝补偿（切 20 mm 方块、卡尺量边长，确认框明确写明会切穿材料）；
 * - 预计时间不准 → 正常刻满 2 次自动校准；
 * - 折叠「更多」保留手工填写单一扫描偏移与机器加速度能力。
 */
function FineCalibrationView({
  connectionStatus = null,
  dryRunStatus = null,
  embedded = false,
  hideInlineBack = false,
  backLabel = "雕刻机",
  onBack = null,
  onOpenJog = null,
  onOpenConnection = null,
  onStartTestBurn = null,
  library,
  machine,
  testBurn,
  setSelectedMaterial,
  setSelectedThickness,
  materialNames,
  activeMaterial,
  thicknessKeys,
  activeThickness,
}) {
  const [activeCalKind, setActiveCalKind] = useState("");
  const [localTestBurnPurpose, setLocalTestBurnPurpose] = useState("");
  const [matPickerOpen, setMatPickerOpen] = useState(false);

  const cal = useFineCalibration({
    material: activeMaterial,
    thickness: activeThickness,
    readOnly: library.readOnly,
    connectionForm: machine.form,
    patternPreview: testBurn.matrixPreview,
    onGeneratePattern: testBurn.generateWizardPattern,
    activeStep: activeCalKind === "time" ? "time" : "all",
  });

  // 手工填扫描偏移与加速度草稿（收进“更多”）
  const currentFillSettings = useMemo(
    () => readFillSettingsWithMachineCalibration(readFillSettings, machine.form),
    [machine.form],
  );
  const [manualOffset, setManualOffset] = useState(() => String(currentFillSettings.scanOffsetMm ?? "0"));
  const [manualAccel, setManualAccel] = useState(() => String(currentFillSettings.accelerationMmS2 ?? ""));
  const [manualFeedback, setManualFeedback] = useState("");

  const surface = isSurfaceKey(activeThickness);

  const statusTextFor = (stepId) => {
    const rec = cal.getStepRecord(stepId);
    if (rec?.status === "done") return "做过";
    if (rec?.status === "skipped") return "已跳过";
    return undefined;
  };

  const openTestFlow = (purpose) => {
    if (onStartTestBurn) {
      onStartTestBurn({ material: activeMaterial, thickness: activeThickness, purpose });
    } else {
      setLocalTestBurnPurpose(purpose);
    }
  };

  const handleSaveManualCalibration = async () => {
    setManualFeedback("");
    const res = await cal.saveManualMachineCalibration({
      scanOffsetMm: manualOffset,
      accelerationMmS2: manualAccel,
    });
    setManualFeedback(res.ok ? "已保存机器扫描偏移与加速度设置。" : (res.error || "保存失败"));
  };

  const timeActive = Boolean(cal.timeStatus?.targets?.some((t) => t.active));

  return (
    <div
      className={`m-mat-page${embedded ? " is-embedded m-split-readable" : ""}`}
      data-testid="fine-cal-page"
      data-cal-material={activeMaterial}
      data-cal-thickness={activeThickness}
    >
      {embedded ? (
        <SplitPaneHeader
          title="让它刻得更准"
          subtitle="遇到哪种雕刻问题，点进去照着调。每项都会先确认再动机器。"
          backLabel={onBack && !hideInlineBack ? backLabel : ""}
          onBack={onBack && !hideInlineBack ? onBack : null}
          backTestId="fine-cal-back"
        />
      ) : (
        <header className="m-mat-head">
          {onBack && !hideInlineBack ? (
            <div className="m-mat-head-back">
              <LinkButton back onClick={onBack} data-testid="fine-cal-back">
                {backLabel}
              </LinkButton>
            </div>
          ) : null}
          <h1 className="m-mat-h1">让它刻得更准</h1>
          <p className="m-mat-sub">
            遇到哪种雕刻问题，点进去照着调。每项都会先确认再动机器。
          </p>
        </header>
      )}

      {library.readOnly ? (
        <div className="m-mat-banner">
          <Warn tone="info">当前为只读连接：只能查看说明和进度，测试与保存请在电脑上进行。</Warn>
        </div>
      ) : null}

      {materialNames.length > 0 ? (
        <Group label="按哪种材料和厚度调">
          <Row
            swatch={<Swatch image={materialLook(activeMaterial).swatch} />}
            title={activeMaterial}
            subtitle={surface ? "不分厚度（只刻表面） · 不支持后三项实测" : `厚度 ${activeThickness} mm`}
            value={materialNames.length > 1 || thicknessKeys.length > 1 ? (matPickerOpen ? "收起" : "换材料") : undefined}
            chevron={materialNames.length > 1 || thicknessKeys.length > 1}
            onClick={
              materialNames.length > 1 || thicknessKeys.length > 1
                ? () => setMatPickerOpen((prev) => !prev)
                : undefined
            }
          />
          {matPickerOpen && (materialNames.length > 1 || thicknessKeys.length > 1) ? (
            <CardBlock className="m-mat-stack">
              {materialNames.length > 1 ? (
                <div className="m-mat-inline-actions m-mat-picker-list">
                  {materialNames.map((matName) => (
                    <Button
                      key={matName}
                      variant={matName === activeMaterial ? "pri" : "sec"}
                      size="sm"
                      onClick={() => {
                        setSelectedMaterial(matName);
                        const nextKeys = sortedThicknessKeys(library.materials?.[matName]);
                        if (nextKeys.length > 0) setSelectedThickness(nextKeys[0]);
                      }}
                    >
                      {matName}
                    </Button>
                  ))}
                </div>
              ) : null}
              {thicknessKeys.length > 1 ? (
                <Segmented
                  size="sm"
                  label="校准厚度"
                  value={activeThickness}
                  onChange={setSelectedThickness}
                  options={thicknessKeys.map((k) => ({
                    value: k,
                    label: isSurfaceKey(k) ? "表面" : `${k} mm`,
                  }))}
                />
              ) : null}
            </CardBlock>
          ) : null}
        </Group>
      ) : null}

      <Group label="按毛病找" note="不做也能正常刻，遇到下面这些情况再来调就行。">
        <Row
          title="颜色太浅或太深"
          subtitle="试刻一片格子，拍照自动挑功率和速度"
          value={statusTextFor("matrix")}
          chevron
          onClick={() => openTestFlow("raster")}
          data-testid="fine-cal-item-matrix"
        />
        <Row
          title="涂满时中间露出一条条底色，或者发糊"
          subtitle="线有多密（刻一排不同线距的小方块）"
          value={statusTextFor("interval")}
          chevron
          onClick={() => openTestFlow("interval")}
          data-testid="fine-cal-item-interval"
        />
        <Row
          title="边缘发毛、像锯齿"
          subtitle="来回对齐（刻方块 → 用尺量错位 → 填数）"
          value={statusTextFor("scan_offset")}
          chevron
          disabled={surface}
          disabledReason="请先在上方选一个具体厚度"
          onClick={() => setActiveCalKind("scan_offset")}
          data-testid="fine-cal-item-scan-offset"
        />
        <Row
          title="涂满两头有黑点"
          subtitle="两头多走一点（刻左右两块对比过扫描）"
          value={statusTextFor("overscan")}
          chevron
          disabled={surface}
          disabledReason="请先在上方选一个具体厚度"
          onClick={() => setActiveCalKind("overscan")}
          data-testid="fine-cal-item-overscan"
        />
        <Row
          title="切下来尺寸偏小"
          subtitle="切缝补偿（切 20 mm 方块 → 卡尺量边长 → 填数）"
          value={statusTextFor("kerf")}
          chevron
          disabled={surface}
          disabledReason="请先在上方选一个具体厚度"
          onClick={() => setActiveCalKind("kerf")}
          data-testid="fine-cal-item-kerf"
        />
        <Row
          title="预计时间不准"
          subtitle="正常刻满 2 次会自己学准，也能在这里清除记录"
          value={timeActive ? "已校准" : "自动"}
          chevron
          onClick={() => setActiveCalKind("time")}
          data-testid="fine-cal-item-time"
        />
      </Group>

      {/* 折叠“更多”：保留手工填单一扫描偏移、偏移表和加速度 */}
      <Group>
        <Disclosure
          title="更多：手工填写扫描偏移与加速度"
          summary="直接填机器数值"
          data-testid="fine-cal-more"
        >
          <div className="m-mat-stack">
            {manualFeedback ? (
              <Warn tone={manualFeedback.includes("失败") ? "error" : "info"}>
                {manualFeedback}
              </Warn>
            ) : null}
            <div className="m-mat-grid2">
              <Field
                label="单一扫描偏移"
                type="number"
                unit="mm"
                step="0.01"
                value={manualOffset}
                readOnly={library.readOnly}
                onChange={setManualOffset}
                hint="没有按速度分表时使用"
                data-testid="fine-cal-manual-offset"
              />
              <Field
                label="机器加速度（$120/$121）"
                type="number"
                unit="mm/s²"
                value={manualAccel}
                readOnly={library.readOnly}
                onChange={setManualAccel}
                hint="留空则按固件读回或默认值算过扫描和用时"
                data-testid="fine-cal-manual-accel"
              />
            </div>
            {Array.isArray(currentFillSettings.scanOffsetTable) && currentFillSettings.scanOffsetTable.length > 0 ? (
              <p className="m-mat-inline-note m-num">
                当前偏移表：
                {currentFillSettings.scanOffsetTable.map((r) => `${r.speed}→${r.offset}mm`).join("，")}
              </p>
            ) : null}
            {!library.readOnly ? (
              <Button
                variant="pri"
                size="sm"
                onClick={() => void handleSaveManualCalibration()}
                data-testid="fine-cal-manual-save-btn"
              >
                保存机器参数
              </Button>
            ) : null}
          </div>
        </Disclosure>
      </Group>

      <FineCalibrationSheet
        open={Boolean(activeCalKind)}
        kind={activeCalKind}
        onClose={() => setActiveCalKind("")}
        material={activeMaterial}
        thickness={activeThickness}
        readOnly={library.readOnly}
        connectionStatus={connectionStatus}
        cal={cal}
        testBurn={testBurn}
      />

      {!onStartTestBurn ? (
        <TestBurnSheet
          open={Boolean(localTestBurnPurpose)}
          onClose={() => setLocalTestBurnPurpose("")}
          material={activeMaterial}
          thickness={activeThickness}
          purpose={localTestBurnPurpose || "raster"}
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          onOpenJog={onOpenJog}
          onOpenConnection={onOpenConnection}
          onWizardChange={cal.updateWizard}
          library={library}
          machine={machine}
          testBurn={testBurn}
        />
      ) : null}
    </div>
  );
}

function matchThicknessKey(keys, raw) {
  if (!raw || !Array.isArray(keys) || keys.length === 0) return "";
  const text = String(raw);
  if (keys.includes(text)) return text;
  return keys.find((k) => thicknessesEqual(k, text)) || "";
}

function useFineCalibrationSelection({ initialMaterial, initialThickness, library }) {
  const materialNames = useMemo(() => Object.keys(library.materials || {}), [library.materials]);
  const [selectedMaterial, setSelectedMaterial] = useState(initialMaterial || "");
  const [selectedThickness, setSelectedThickness] = useState(initialThickness ? String(initialThickness) : "");

  useEffect(() => {
    setSelectedMaterial(initialMaterial || "");
    setSelectedThickness(initialThickness ? String(initialThickness) : "");
  }, [initialMaterial, initialThickness]);

  const activeMaterial = selectedMaterial && library.materials?.[selectedMaterial]
    ? selectedMaterial
    : initialMaterial && library.materials?.[initialMaterial]
      ? initialMaterial
      : materialNames[0] || initialMaterial || "椴木";
  const thicknessKeys = useMemo(
    () => sortedThicknessKeys(library.materials?.[activeMaterial]),
    [library.materials, activeMaterial],
  );
  const activeThickness =
    matchThicknessKey(thicknessKeys, selectedThickness)
    || matchThicknessKey(thicknessKeys, initialThickness)
    || thicknessKeys[0]
    || (initialThickness ? String(initialThickness) : "3");

  return {
    materialNames,
    setSelectedMaterial,
    setSelectedThickness,
    activeMaterial,
    thicknessKeys,
    activeThickness,
  };
}

function BoundFineCalibrationPage({
  initialMaterial = "",
  initialThickness = "",
  library,
  machine,
  testBurn,
  ...rest
}) {
  const sel = useFineCalibrationSelection({ initialMaterial, initialThickness, library });
  return (
    <FineCalibrationView
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...sel}
      {...rest}
    />
  );
}

function BoundFineCalibrationPageWithEnv({
  connectionStatus = null,
  library: externalLibrary = null,
  machine: externalMachine = null,
  testBurn,
  ...rest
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
  return (
    <BoundFineCalibrationPage
      connectionStatus={connectionStatus}
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...rest}
    />
  );
}

function StandaloneFineCalibrationPage({
  connectionStatus = null,
  dryRunStatus = null,
  initialMaterial = "",
  initialThickness = "",
  library: externalLibrary = null,
  machine: externalMachine = null,
  ...rest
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
  const sel = useFineCalibrationSelection({ initialMaterial, initialThickness, library });
  const testBurn = useTestBurn({
    machine,
    connectionStatus,
    dryRunStatus,
    materials: library.materials,
    material: sel.activeMaterial,
    thickness: sel.activeThickness,
    readOnly: library.readOnly,
    defaultTestType: "card",
    restoreActive: true,
    onReloadLibrary: library.reload,
  });
  return (
    <FineCalibrationView
      connectionStatus={connectionStatus}
      dryRunStatus={dryRunStatus}
      library={library}
      machine={machine}
      testBurn={testBurn}
      {...sel}
      {...rest}
    />
  );
}

/**
 * 「让它刻得更准」页面入口：
 * 外壳已传 `testBurn` 时直接消费共享实例，绝不再建第二份 `useTestBurn`。
 */
export function FineCalibrationPage(props) {
  const { testBurn = null, library = null, machine = null } = props;
  if (testBurn) {
    if (library && machine) {
      return <BoundFineCalibrationPage {...props} testBurn={testBurn} library={library} machine={machine} />;
    }
    return <BoundFineCalibrationPageWithEnv {...props} testBurn={testBurn} library={library} machine={machine} />;
  }
  return <StandaloneFineCalibrationPage {...props} />;
}
