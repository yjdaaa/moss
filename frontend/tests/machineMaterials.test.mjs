import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  buildMachineMaterialClearPayload,
  buildMachineMaterialSetPayload,
  buildMaterialDualRows,
  canSubmitMaterialModalSave,
  defaultSelectCellSaveTarget,
  findMachineMaterialEntry,
  formatMaterialParamsLine,
  formatParamSourceLabel,
  formatShortMonthDay,
  parseMachineMaterialKey,
  resolveMachineTargetMode,
} from "../src/shared/materials/machineMaterials.js";

const FRONTEND_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const SAMPLE_LIBRARY = {
  椴木: {
    aliases: ["basswood", "木牌"],
    thicknesses: {
      "3": {
        engrave: {
          raster: { laser_max_power: 420, feed_rate: 1800, passes: 1, pixel_size_mm: 0.1 },
          outline: { laser_max_power: 350, feed_rate: 1500, passes: 1 },
        },
        cut: { laser_max_power: 850, feed_rate: 320, passes: 2 },
      },
      surface: {
        engrave: {
          raster: { laser_max_power: 380, feed_rate: 2000, passes: 1 },
        },
      },
    },
  },
};

test("来源标签格式化（r111）：区分机器实测（含/不含机器名与月/日）和通用推荐", () => {
  const ts = Math.floor(new Date(2026, 11, 13, 10, 30, 0).getTime() / 1000);
  assert.equal(formatShortMonthDay(ts), "12/13");
  assert.equal(formatShortMonthDay(0), "");
  assert.equal(formatShortMonthDay(null), "");

  const machineSource = {
    kind: "machine",
    machine_name: "Studio-3020",
    source: "test_card",
    updated_at: ts,
  };
  assert.equal(formatParamSourceLabel(machineSource), "这台机器实测 · 12/13");
  assert.equal(formatParamSourceLabel(machineSource, { includeMachineName: true }), "这台机器实测 · Studio-3020 · 12/13");
  assert.equal(
    formatParamSourceLabel({ kind: "machine", machine_name: "Studio-3020", updated_at: 0 }, { includeMachineName: true }),
    "这台机器实测 · Studio-3020",
  );
  assert.equal(formatParamSourceLabel({ kind: "machine", updated_at: 0 }), "这台机器实测");
  assert.equal(formatParamSourceLabel({ kind: "library" }), "通用推荐");
  assert.equal(formatParamSourceLabel(null), "通用推荐");
});

test("机器材料表键解析与查找：支持别名、大小写不敏感、数值等价厚度与表面通用条目", () => {
  assert.deepEqual(parseMachineMaterialKey("椴木|3|raster"), { material: "椴木", thickness: "3", mode: "raster" });
  assert.deepEqual(parseMachineMaterialKey("椴木|surface|photo"), { material: "椴木", thickness: "surface", mode: "photo" });
  assert.equal(parseMachineMaterialKey("椴木|surface|cut"), null, "表面通用条目禁止切割用途");
  assert.equal(parseMachineMaterialKey("bad-key"), null);

  const machine = {
    id: "m-1",
    display_name: "Studio-3020",
    materials: {
      "Basswood|3.0|raster": { laser_max_power: 460, feed_rate: 2000, passes: 1, updated_at: 1000 },
      "椴木|3|photo": { laser_max_power: 410, feed_rate: 2200, passes: 1, midtone_gamma: 1.35, updated_at: 2000 },
    },
  };
  const hitByAlias = findMachineMaterialEntry(machine, "椴木", ["basswood"], "3", "raster");
  assert.equal(hitByAlias?.entry?.laser_max_power, 460);
  const hitPhoto = findMachineMaterialEntry(machine, "椴木", [], "3.0", "photo");
  assert.equal(hitPhoto?.entry?.midtone_gamma, 1.35);
  assert.equal(findMachineMaterialEntry(machine, "椴木", [], "3", "cut"), null);

  assert.equal(
    formatMaterialParamsLine({ laser_max_power: 425, feed_rate: 1800, passes: 2 }),
    "功率 42.5% · 速度 1800 mm/min · 2 遍",
  );
  assert.equal(
    formatMaterialParamsLine({ laser_max_power: 410, feed_rate: 2200, passes: 1, midtone_gamma: 1.35 }, { includeMidtone: true }),
    "功率 41% · 速度 2200 mm/min · 1 遍 · 中间调 1.35",
  );
  assert.equal(
    formatMaterialParamsLine({ laser_max_power: 410, feed_rate: 2200, passes: 1 }, { includeMidtone: true }),
    "功率 41% · 速度 2200 mm/min · 1 遍 · 中间调 1.00",
  );
});

test("材料实验室两份参数展示数据：区分未连机器、已连已实测、未实测、照片中间调与表面通用", () => {
  const ts = Math.floor(new Date(2026, 11, 13, 8, 0, 0).getTime() / 1000);

  // 1) 未连机器或机器未登记：上方提示 + 只显示通用推荐 + 无清除按钮
  const disconnected = buildMaterialDualRows({
    materialsMap: SAMPLE_LIBRARY,
    materialName: "椴木",
    thicknessKey: "3",
    registeredMachine: null,
  });
  assert.equal(disconnected.connectedRegistered, false);
  assert.equal(disconnected.headerNotice, "连上机器后显示这台机器的实测参数");
  assert.deepEqual(disconnected.rows.map((r) => r.mode), ["raster", "outline", "cut", "photo"]);
  assert.equal(disconnected.rows[0].sourceLabel, "通用推荐");
  assert.equal(disconnected.rows[0].effectiveText, "功率 42% · 速度 1800 mm/min · 1 遍");
  assert.equal(disconnected.rows[0].canClear, false);
  assert.equal(disconnected.rows[0].uncalibratedHint, "");
  assert.equal(disconnected.rows[3].label, "照片");
  assert.match(disconnected.rows[3].effectiveText, /中间调 1\.00/);

  // 2) 已连已登记机器：光栅与照片有实测，轮廓与切割未实测
  const machine = {
    id: "m-1",
    display_name: "Studio-3020",
    materials: {
      "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, source: "test_card", updated_at: ts },
      "椴木|3|photo": { laser_max_power: 400, feed_rate: 2400, passes: 1, midtone_gamma: 1.35, source: "test_card", updated_at: ts },
    },
  };
  const connected = buildMaterialDualRows({
    materialsMap: SAMPLE_LIBRARY,
    materialName: "椴木",
    thicknessKey: "3",
    registeredMachine: machine,
  });
  assert.equal(connected.connectedRegistered, true);
  assert.equal(connected.headerNotice, "");
  const [raster, outline, cut, photo] = connected.rows;

  assert.equal(raster.hasMachineValue, true);
  assert.equal(raster.canClear, true);
  assert.equal(raster.sourceLabel, "这台机器实测 · Studio-3020 · 12/13");
  assert.equal(raster.effectiveText, "功率 48% · 速度 2100 mm/min · 1 遍");
  assert.equal(raster.libraryFallbackText, "通用推荐：功率 42% · 速度 1800 mm/min · 1 遍（没有实测值时才用）");
  assert.equal(raster.uncalibratedHint, "");

  assert.equal(outline.hasMachineValue, false);
  assert.equal(outline.canClear, false);
  assert.equal(outline.sourceLabel, "通用推荐");
  assert.equal(outline.uncalibratedHint, "还没在这台机器上实测");

  assert.equal(cut.hasMachineValue, false);
  assert.equal(cut.uncalibratedHint, "还没在这台机器上实测");

  assert.equal(photo.hasMachineValue, true);
  assert.equal(photo.canClear, true);
  assert.equal(photo.sourceLabel, "这台机器实测 · Studio-3020 · 12/13");
  assert.equal(photo.effectiveText, "功率 40% · 速度 2400 mm/min · 1 遍 · 中间调 1.35");
  assert.match(photo.libraryFallbackText, /通用推荐：功率 42% · 速度 1800 mm\/min · 1 遍 · 中间调 1\.00（没有实测值时才用）/);

  // 3) 仅光栅有实测、照片未单独实测：照片行如实反映沿用光栅实测 + 中间调 1.00，同时提示未实测且不可误清
  const rasterOnlyMachine = {
    id: "m-1",
    display_name: "Studio-3020",
    materials: {
      "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, source: "select_cell", updated_at: ts },
    },
  };
  const photoFallback = buildMaterialDualRows({
    materialsMap: SAMPLE_LIBRARY,
    materialName: "椴木",
    thicknessKey: "3",
    registeredMachine: rasterOnlyMachine,
  }).rows.find((r) => r.mode === "photo");
  assert.equal(photoFallback.hasMachineValue, false);
  assert.equal(photoFallback.canClear, false);
  assert.equal(photoFallback.sourceKind, "machine_fallback");
  assert.equal(photoFallback.effectiveText, "功率 48% · 速度 2100 mm/min · 1 遍 · 中间调 1.00");
  assert.match(photoFallback.uncalibratedHint, /还没在这台机器上实测/);

  // 4) 表面通用条目不含切割行
  const surfaceView = buildMaterialDualRows({
    materialsMap: SAMPLE_LIBRARY,
    materialName: "椴木",
    thicknessKey: "surface",
    registeredMachine: machine,
  });
  assert.deepEqual(surfaceView.rows.map((r) => r.mode), ["raster", "outline", "photo"]);
});

test("保存位置默认项与校验规则、set/clear 载荷构造", () => {
  assert.equal(defaultSelectCellSaveTarget({ test_type: "card" }), "machine", "综合测试卡默认存这台机器");
  assert.equal(defaultSelectCellSaveTarget({ test_type: "matrix" }), "library", "普通矩阵默认存通用推荐");
  assert.equal(defaultSelectCellSaveTarget({ test_type: "interval" }), "library", "线距测试默认存通用推荐");
  assert.equal(defaultSelectCellSaveTarget(null), "library");

  assert.equal(canSubmitMaterialModalSave({ isEditing: false, hasConnectedMachine: true, saveTarget: "" }), true);
  assert.equal(canSubmitMaterialModalSave({ isEditing: true, hasConnectedMachine: false, saveTarget: "" }), true);
  assert.equal(canSubmitMaterialModalSave({ isEditing: true, hasConnectedMachine: true, saveTarget: "" }), false, "未选不能保存");
  assert.equal(canSubmitMaterialModalSave({ isEditing: true, hasConnectedMachine: true, saveTarget: "machine" }), true);
  assert.equal(canSubmitMaterialModalSave({ isEditing: true, hasConnectedMachine: true, saveTarget: "library" }), true);

  assert.equal(resolveMachineTargetMode({ machineMode: "photo", laserMode: "engrave", engravingMode: "raster" }), "photo");
  assert.equal(resolveMachineTargetMode({ laserMode: "cut" }), "cut");
  assert.equal(resolveMachineTargetMode({ laserMode: "engrave", engravingMode: "outline" }), "outline");
  assert.equal(resolveMachineTargetMode({ laserMode: "engrave", engravingMode: "raster" }), "raster");

  const setPhoto = buildMachineMaterialSetPayload({
    target: "192.168.1.10:23",
    material: "椴木",
    thickness: "3",
    mode: "photo",
    powerPercent: 45,
    feedRate: 2000,
    passes: 1,
    lineIntervalMm: 0.1,
    midtoneGamma: 1.3,
    source: "manual",
  });
  assert.deepEqual(setPhoto.payload, {
    action: "set_material_params",
    target: "192.168.1.10:23",
    material: "椴木",
    thickness_mm: 3,
    mode: "photo",
    params: {
      laser_max_power: 450,
      feed_rate: 2000,
      passes: 1,
      line_interval_mm: 0.1,
      midtone_gamma: 1.3,
    },
    source: "manual",
  });

  const setSurface = buildMachineMaterialSetPayload({
    target: "COM3@115200",
    material: "椴木",
    thickness: "surface",
    mode: "raster",
    laserMaxPower: 400,
    feedRate: 1800,
    passes: 1,
    midtoneGamma: 1.3, // 非 photo 模式不得携带 midtone_gamma
  });
  assert.equal(setSurface.payload.surface, true);
  assert.equal("thickness_mm" in setSurface.payload, false);
  assert.equal("midtone_gamma" in setSurface.payload.params, false);

  assert.match(
    buildMachineMaterialSetPayload({
      target: "COM3@115200",
      material: "椴木",
      thickness: "surface",
      mode: "cut",
      powerPercent: 80,
      feedRate: 300,
    }).error,
    /表面通用/,
  );

  const clearReq = buildMachineMaterialClearPayload({
    target: "192.168.1.10:23",
    material: "椴木",
    thickness: "3",
    mode: "photo",
  });
  assert.deepEqual(clearReq.payload, {
    action: "clear_material_params",
    target: "192.168.1.10:23",
    material: "椴木",
    thickness_mm: 3,
    mode: "photo",
  });
});

test("组件 SSR 渲染（r111）：材料实验室两份列表、只读隐藏按钮、弹窗单选未选禁保存、工作台来源与中间调", async () => {
  const server = await getViteSsrServer();
  const { LabParamsPanel } = await server.ssrLoadModule("/src/components/material-lab/LabParamsPanel.jsx");
    const { MaterialSaveTargetModal } = await server.ssrLoadModule("/src/components/material-lab/MaterialSaveTargetModal.jsx");
    const { MaterialModal } = await server.ssrLoadModule("/src/components/MaterialModal.jsx");
    const { WorkbenchMaterialCard } = await server.ssrLoadModule("/src/components/workbench/WorkbenchMaterialCard.jsx");
    const { WorkbenchMonitorCard } = await server.ssrLoadModule("/src/components/workbench/WorkbenchMonitorCard.jsx");
    const { WorkbenchImageTool } = await server.ssrLoadModule("/src/components/workbench/WorkbenchImageTool.jsx");
    const { DEFAULT_IMAGE_EXTRAS } = await server.ssrLoadModule("/src/shared/engrave/workbenchParams.js");

    const ts = Math.floor(new Date(2026, 11, 13, 14, 0, 0).getTime() / 1000);
    const machine = {
      id: "m-1",
      display_name: "Studio-3020",
      target: "192.168.1.10:23",
      materials: {
        "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, source: "test_card", updated_at: ts },
        "椴木|3|photo": { laser_max_power: 400, feed_rate: 2400, passes: 1, midtone_gamma: 1.35, source: "test_card", updated_at: ts },
      },
    };
    const baseLabProps = {
      materials: SAMPLE_LIBRARY,
      readOnly: false,
      selectedMaterial: "椴木",
      selectedThickness: "3",
      currentMatThicknesses: ["3", "surface"],
      hasSavedCell: true,
      editorStatus: "",
      activeMode: "raster",
      handleModeChange: () => {},
      handleDeleteCurrentThickness: () => {},
      handleSaveParams: () => {},
      setMaterialModalData: () => {},
      setShowMaterialModal: () => {},
      minPower: 0,
      setMinPower: () => {},
      maxPower: 420,
      setMaxPower: () => {},
      feedRate: 1800,
      setFeedRate: () => {},
      travelRate: 3000,
      setTravelRate: () => {},
      passes: 1,
      setPasses: () => {},
      pixelSize: 0.1,
      setPixelSize: () => {},
      threshold: -1,
      setThreshold: () => {},
      aliases: "basswood, 木牌",
      setAliases: () => {},
      entryTitle: "",
      setEntryTitle: () => {},
      notes: "",
      setNotes: () => {},
      onClearMachineParam: () => {},
    };

    // 1) 未连机器：上方一行提示 + 只显示通用推荐 + 无清除按钮
    const disconnectedLab = renderToStaticMarkup(React.createElement(LabParamsPanel, baseLabProps));
    assert.match(disconnectedLab, /id="lab-dual-params-notice"[^>]*>连上机器后显示这台机器的实测参数</);
    assert.doesNotMatch(disconnectedLab, /lab-clear-machine-|还没在这台机器上实测/);
    assert.match(disconnectedLab, /保存到材料库/);
    assert.doesNotMatch(disconnectedLab, /通用推荐：/, "来源标签已写“通用推荐”，行内不再重复");
    assert.match(disconnectedLab, /lab-dual-source-pill[^>]*>通用推荐</);

    // 2) 已连已登记机器：显示当前生效、机器名与月/日、通用推荐小字、未实测提示、照片行与清除实测值按钮
    const connectedLab = renderToStaticMarkup(
      React.createElement(LabParamsPanel, { ...baseLabProps, registeredMachine: machine }),
    );
    assert.doesNotMatch(connectedLab, /id="lab-dual-params-notice"/);
    assert.match(connectedLab, /这台机器实测 · Studio-3020 · 12\/13/);
    assert.match(connectedLab, /当前生效：<span class="mono">功率 48% · 速度 2100 mm\/min · 1 遍<\/span>/);
    assert.match(connectedLab, /通用推荐：功率 42% · 速度 1800 mm\/min · 1 遍（没有实测值时才用）/);
    assert.match(connectedLab, /还没在这台机器上实测/);
    assert.match(connectedLab, /照片[\s\S]*?中间调 1\.35/);
    assert.match(connectedLab, /id="lab-clear-machine-raster"[^>]*>清除实测值</);
    assert.match(connectedLab, /id="lab-clear-machine-photo"[^>]*>清除实测值</);
    assert.doesNotMatch(connectedLab, /id="lab-clear-machine-outline"/);
    assert.match(connectedLab, /id="lab-save-params"[^>]*>[\s\S]*?保存参数</);

    // 3) 只读客户端：隐藏清除与修改按钮
    const readOnlyLab = renderToStaticMarkup(
      React.createElement(LabParamsPanel, { ...baseLabProps, readOnly: true, registeredMachine: machine }),
    );
    assert.doesNotMatch(readOnlyLab, /lab-clear-machine-|清除实测值|id="lab-save-params"|管理材料|删此厚度/);

    // 4) MaterialModal：连着已登记机器编辑时出现单选、默认不预选、保存按钮禁用；未连机器不出现且可保存
    const connectedEditModal = renderToStaticMarkup(
      React.createElement(MaterialModal, {
        visible: true,
        initialData: { name: "椴木", thicknesses: ["3"], power_percent: 48, feed_rate: 2100 },
        connectedMachine: machine,
        onClose: () => {},
      }),
    );
    assert.match(connectedEditModal, /id="mat-save-target-group"/);
    assert.match(connectedEditModal, /只改这台机器（Studio-3020）/);
    assert.match(connectedEditModal, /改通用推荐/);
    assert.doesNotMatch(connectedEditModal, /id="mat-modal-target-machine"[^>]*checked/);
    assert.doesNotMatch(connectedEditModal, /id="mat-modal-target-library"[^>]*checked/);
    assert.match(connectedEditModal, /<button[^>]*disabled=""[^>]*>保存材料<\/button>/, "未选保存位置时保存按钮必须禁用");

    const disconnectedEditModal = renderToStaticMarkup(
      React.createElement(MaterialModal, {
        visible: true,
        initialData: { name: "椴木", thicknesses: ["3"], power_percent: 42, feed_rate: 1800 },
        connectedMachine: null,
        onClose: () => {},
      }),
    );
    assert.doesNotMatch(disconnectedEditModal, /id="mat-save-target-group"/);
    assert.doesNotMatch(disconnectedEditModal, /<button[^>]*disabled=""[^>]*>保存材料<\/button>/);

    // 5) MaterialSaveTargetModal：默认空时禁用确认；综合测试卡默认 machine、普通矩阵默认 library；具备模态安全规范
    const blankTargetModal = renderToStaticMarkup(
      React.createElement(MaterialSaveTargetModal, {
        visible: true,
        title: "选择要修改哪一份参数",
        defaultChoice: "",
        options: [
          { value: "machine", title: "只改这台机器" },
          { value: "library", title: "改通用推荐" },
        ],
        onCancel: () => {},
        onConfirm: () => {},
      }),
    );
    assert.match(blankTargetModal, /id="mat-save-target-confirm"[^>]*disabled=""[^>]*>请先选择保存位置</);

    const cardTargetModal = renderToStaticMarkup(
      React.createElement(MaterialSaveTargetModal, {
        visible: true,
        title: "选这一格存到哪里？",
        defaultChoice: defaultSelectCellSaveTarget({ test_type: "card" }),
        options: [
          { value: "machine", title: "这台机器" },
          { value: "library", title: "通用推荐" },
          { value: "both", title: "两边都存" },
        ],
        onCancel: () => {},
        onConfirm: () => {},
      }),
    );
    assert.match(cardTargetModal, /id="mat-save-target-machine"[^>]*checked=""/);
    assert.doesNotMatch(cardTargetModal, /id="mat-save-target-confirm"[^>]*disabled=""/);
    // n247：主按钮直接写明存到哪里，跟着单选变
    for (const [choice, text] of [["machine", "保存到这台机器"], ["library", "保存到材料库"], ["both", "两边都保存"]]) {
      const html = renderToStaticMarkup(
        React.createElement(MaterialSaveTargetModal, {
          visible: true,
          title: "选这一格存到哪里？",
          defaultChoice: choice,
          options: [
            { value: "machine", title: "这台机器" },
            { value: "library", title: "通用推荐" },
            { value: "both", title: "两边都存" },
          ],
          onCancel: () => {},
          onConfirm: () => {},
        }),
      );
      assert.match(html, new RegExp(`id="mat-save-target-confirm"[^>]*>${text}<`));
    }

    const targetModalSrc = readFileSync(
      path.join(FRONTEND_ROOT, "src/components/material-lab/MaterialSaveTargetModal.jsx"),
      "utf8",
    );
    assert.match(targetModalSrc, /createPortal\(content,\s*document\.body\)/);
    assert.match(targetModalSrc, /isTopmostModalBackdrop\(backdropRef\.current\)/);
    assert.match(targetModalSrc, /aria-modal="true"/);

    // 6) 工作台材质卡：展示来源标签（这台机器实测 · 月/日 或 通用推荐）
    const baseWbMat = {
      activeTool: "image",
      textStyle: "outline",
      imageEngravingMode: "raster",
      materials: [{ name: "椴木", thicknesses: [3], surface: false }],
      selectedMaterial: "椴木",
      setSelectedMaterial: () => {},
      selectedThickness: "3",
      setSelectedThickness: () => {},
      availableThicknesses: [3],
      powerPercent: 40,
      recommendedFeedRate: 2400,
      recommendedPasses: 1,
      hasRecommendation: true,
      setMaterialModalData: () => {},
      setShowMaterialModal: () => {},
      customParams: false,
      setCustomParams: () => {},
      customPower: "40",
      setCustomPower: () => {},
      customFeed: "2400",
      setCustomFeed: () => {},
      customPasses: "1",
      setCustomPasses: () => {},
    };
    const wbMatMachine = renderToStaticMarkup(
      React.createElement(WorkbenchMaterialCard, {
        ...baseWbMat,
        paramSource: { kind: "machine", machine_name: "Studio-3020", updated_at: ts },
      }),
    );
    assert.match(wbMatMachine, /id="wb-params-source"[^>]*>这台机器实测 · 12\/13</);

    const wbMatLibrary = renderToStaticMarkup(
      React.createElement(WorkbenchMaterialCard, {
        ...baseWbMat,
        paramSource: { kind: "library" },
      }),
    );
    assert.match(wbMatLibrary, /id="wb-params-source"[^>]*>通用推荐</);

    // 7) 加工监视舱：参数一行旁显示 artifacts.param_source 与 artifacts.midtone_gamma_source
    const monitorMachine = renderToStaticMarkup(
      React.createElement(WorkbenchMonitorCard, {
        onNavigate: () => {},
        previewUrl: "",
        previewStale: false,
        currentWorkflow: {
          workflow_id: "wf-m-1",
          artifacts: {
            actual_params: { laser_max_power: 400, feed_rate: 2400, passes: 1, power_scale: 1000 },
            param_source: { kind: "machine", machine_name: "Studio-3020", updated_at: ts },
            midtone_gamma: 1.35,
            midtone_gamma_source: "machine",
          },
        },
        dimensions: null,
        sendProgress: null,
        gcodeText: "",
        timeEstimate: null,
        fitNote: "",
        routeNote: "",
        fillNote: "",
        busy: false,
        framingBusy: false,
        overlayStatus: "pending",
        framingShape: "box",
        setFramingShape: () => {},
        connectionForm: {},
        motionPayload: {},
        addLog: () => {},
        adoptDerivedWorkflow: () => {},
        handleGeneratePreview: () => {},
        handleConfirmSend: () => {},
        handleResumeSend: () => {},
        handleFraming: () => {},
        handleExportGcode: () => {},
        handleCancelJob: () => {},
        handleEStop: () => {},
      }),
    );
    assert.match(monitorMachine, /id="wb-actual-params-source"[^>]*>这台机器实测 · 12\/13</);
    assert.match(monitorMachine, /id="wb-actual-midtone-source"[^>]*>中间调 1\.35（这台机器实测）</);

    // 8) 工作台图片中间调滑块：没动过时按机器值显示并标“这台机器实测”；动过后按手动值显示并提供恢复按钮
    const baseImgProps = {
      addLog: () => {},
      uploadedImagePath: "photo.png",
      setUploadedImagePath: () => {},
      uploadedImageName: "photo.png",
      setUploadedImageName: () => {},
      uploadedImageThumb: "",
      setUploadedImageThumb: () => {},
      imageEngravingMode: "raster",
      setImageEngravingMode: () => {},
      imageMode: "jarvis",
      setImageMode: () => {},
      imageExtras: { ...DEFAULT_IMAGE_EXTRAS },
      setImageExtra: () => {},
      imageFields: { halftone: false, grayscale: false },
      applyImageQualityPreset: () => {},
      imageWidthMm: "50",
      setImageWidthMm: () => {},
      imageHeightMm: "",
      setImageHeightMm: () => {},
      fillSettings: null,
      updateFillSettings: null,
      onChangeMidtone: () => {},
      onResetMidtone: () => {},
    };
    const imgUntouchedMachine = renderToStaticMarkup(
      React.createElement(WorkbenchImageTool, {
        ...baseImgProps,
        midtoneTouched: false,
        machineMidtoneGamma: 1.35,
      }),
    );
    assert.match(imgUntouchedMachine, /id="wb-image-midtone-value">1\.35 · 更深 · 这台机器实测</);
    assert.match(imgUntouchedMachine, /id="wb-image-midtone"[^>]*value="1\.35"/);
    assert.doesNotMatch(imgUntouchedMachine, /id="wb-image-midtone-reset"/);

    const imgTouchedBackToOne = renderToStaticMarkup(
      React.createElement(WorkbenchImageTool, {
        ...baseImgProps,
        imageExtras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "1" },
        midtoneTouched: true,
        machineMidtoneGamma: 1.35,
      }),
    );
    assert.match(imgTouchedBackToOne, /id="wb-image-midtone-value">1\.00 · 不调整</);
    assert.match(imgTouchedBackToOne, /id="wb-image-midtone"[^>]*value="1"/);
    assert.match(imgTouchedBackToOne, /id="wb-image-midtone-reset"[^>]*>恢复机器实测</);
});

test("F13：LabParamsPanel 打开弹窗带 line_interval_mm，选只改这台机器预填机器当前值且改过厚度时提示并还原", async () => {
  const server = await getViteSsrServer();
  const prevWindow = globalThis.window;
  const mockWin = new EventTarget();
  mockWin.addEventListener = mockWin.addEventListener.bind(mockWin);
  mockWin.removeEventListener = mockWin.removeEventListener.bind(mockWin);
  globalThis.window = mockWin;

  const findEl = (node, pred) => {
    if (!node || typeof node !== "object") return null;
    if (Array.isArray(node)) {
      for (const item of node) {
        const hit = findEl(item, pred);
        if (hit) return hit;
      }
      return null;
    }
    if (pred(node)) return node;
    return findEl(node.props?.children, pred);
  };

  const createHost = (RenderFn) => {
    const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
    const slots = [];
    const effects = [];
    let cursor = 0;
    let lastProps = {};
    let lastTree = null;
    let scheduled = false;
    const depsSame = (a, b) =>
      Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
    const dispatcher = {
      useState(init) {
        const idx = cursor++;
        if (!(idx in slots)) slots[idx] = typeof init === "function" ? init() : init;
        const setState = (next) => {
          const prev = slots[idx];
          const val = typeof next === "function" ? next(prev) : next;
          if (!Object.is(prev, val)) {
            slots[idx] = val;
            if (!scheduled) {
              scheduled = true;
              queueMicrotask(() => {
                scheduled = false;
                runRender(lastProps);
              });
            }
          }
        };
        return [slots[idx], setState];
      },
      useRef(init) {
        const idx = cursor++;
        if (!(idx in slots)) slots[idx] = { current: init };
        return slots[idx];
      },
      useEffect(create, deps) {
        const idx = cursor++;
        const prev = effects[idx];
        if (!prev || !depsSame(prev.deps, deps)) {
          effects[idx] = { create, deps, cleanup: prev?.cleanup, pending: true };
        }
      },
      useCallback(fn, deps) {
        const idx = cursor++;
        const prev = slots[idx];
        if (prev && depsSame(prev.deps, deps)) return prev.fn;
        slots[idx] = { fn, deps };
        return fn;
      },
      useMemo(factory, deps) {
        const idx = cursor++;
        const prev = slots[idx];
        if (prev && depsSame(prev.deps, deps)) return prev.val;
        const val = factory();
        slots[idx] = { val, deps };
        return val;
      },
      useLayoutEffect(create, deps) {
        return this.useEffect(create, deps);
      },
    };
    const runRender = (props) => {
      lastProps = props;
      const prevDisp = internals.ReactCurrentDispatcher.current;
      internals.ReactCurrentDispatcher.current = dispatcher;
      try {
        cursor = 0;
        lastTree = RenderFn(props);
      } finally {
        internals.ReactCurrentDispatcher.current = prevDisp;
      }
      for (const eff of effects) {
        if (eff?.pending) {
          eff.pending = false;
          if (typeof eff.cleanup === "function") eff.cleanup();
          eff.cleanup = eff.create();
        }
      }
      return lastTree;
    };
    return {
      render: runRender,
      tree: () => lastTree,
      unmount() {
        for (const eff of effects) {
          if (typeof eff?.cleanup === "function") eff.cleanup();
        }
      },
    };
  };

  try {
    const { LabParamsPanel } = await server.ssrLoadModule("/src/components/material-lab/LabParamsPanel.jsx");
    const { MaterialModal } = await server.ssrLoadModule("/src/components/MaterialModal.jsx");

    // 1) LabParamsPanel 点击“管理材料”打开弹窗必须带上 line_interval_mm
    let openedData = null;
    let modalShown = false;
    const labTree = LabParamsPanel({
      materials: SAMPLE_LIBRARY,
      readOnly: false,
      selectedMaterial: "椴木",
      selectedThickness: "3",
      currentMatThicknesses: ["3"],
      hasSavedCell: true,
      editorStatus: "",
      activeMode: "raster",
      handleModeChange: () => {},
      handleDeleteCurrentThickness: () => {},
      handleSaveParams: () => {},
      setMaterialModalData: (d) => { openedData = d; },
      setShowMaterialModal: (v) => { modalShown = v; },
      maxPower: 420,
      setMaxPower: () => {},
      feedRate: 1800,
      setFeedRate: () => {},
      passes: 1,
      setPasses: () => {},
      pixelSize: 0.08,
      setPixelSize: () => {},
      aliases: "basswood",
      setAliases: () => {},
      entryTitle: "",
      setEntryTitle: () => {},
      notes: "",
      setNotes: () => {},
      registeredMachine: null,
    });
    const manageBtn = findEl(
      labTree,
      (el) => el.type === "button" && el.props?.title === "增删厚度规格或删除整个材料",
    );
    assert.ok(manageBtn, "应找到管理材料按钮");
    manageBtn.props.onClick();
    assert.equal(modalShown, true);
    assert.equal(openedData?.line_interval_mm, 0.08, "打开弹窗必须携带当前线距 line_interval_mm");

    // 2) MaterialModal：连着已登记机器时选“只改这台机器”，预填机器当前生效值；改过厚度后再选则还原厚度并提示
    const machine = {
      id: "m-1",
      display_name: "Studio-3020",
      target: "192.168.1.10:23",
      materials: {
        "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, line_interval_mm: 0.09 },
      },
    };
    const dialogEl = MaterialModal({
      visible: true,
      initialData: openedData,
      connectedMachine: machine,
      onClose: () => {},
    });
    const host = createHost(dialogEl.type);
    try {
      host.render(dialogEl.props);
      await new Promise((r) => setTimeout(r, 10));

      // 先在弹窗里修改厚度为 "3, 5"
      const thickInput = findEl(host.tree(), (el) => el.type === "input" && el.props?.id === "mat-f-thick");
      assert.ok(thickInput, "应找到厚度输入框");
      thickInput.props.onChange({ target: { value: "3, 5" } });
      await new Promise((r) => setTimeout(r, 10));
      assert.equal(
        findEl(host.tree(), (el) => el.type === "input" && el.props?.id === "mat-f-thick")?.props?.value,
        "3, 5",
      );

      // 切换选择“只改这台机器”
      const machineRadio = findEl(
        host.tree(),
        (el) => el.type === "input" && el.props?.id === "mat-modal-target-machine",
      );
      assert.ok(machineRadio, "应找到只改这台机器单选框");
      machineRadio.props.onChange({ target: { checked: true } });
      await new Promise((r) => setTimeout(r, 10));

      // 应预填该机器当前生效值（48% / 2100 mm/min），而非停留在通用库初始值（42% / 1800）
      const powerInput = findEl(host.tree(), (el) => el.type === "input" && el.props?.id === "mat-f-power");
      const speedInput = findEl(host.tree(), (el) => el.type === "input" && el.props?.id === "mat-f-speed");
      assert.equal(Number(powerInput?.props?.value), 48, "选只改这台机器后应预填这台机器的实测功率");
      assert.equal(Number(speedInput?.props?.value), 2100, "选只改这台机器后应预填这台机器的实测速度");

      // 改过厚度后再选“只改这台机器”：应还原原厚度并给出明确提示，不能静默保留假象/丢弃
      const thickAfter = findEl(host.tree(), (el) => el.type === "input" && el.props?.id === "mat-f-thick");
      assert.equal(thickAfter?.props?.value, "3", "切到只改这台机器后应还原原厚度");
      const resetNotice = findEl(host.tree(), (el) => el.props?.id === "mat-f-thick-reset-notice");
      assert.ok(resetNotice, "应明确提示原厚度已还原、增删厚度需选改通用推荐");
    } finally {
      host.unmount();
    }
  } finally {
    globalThis.window = prevWindow;
  }
});
