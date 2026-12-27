import { makeRenderer } from "./_makeRender.mjs";
import test from "node:test";
import assert from "node:assert/strict";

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

test("组件 SSR 渲染（r111）：材料配方保存位置、只读隐藏按钮、弹窗单选未选禁保存、工作台来源与中间调", async () => {
  const server = await getViteSsrServer();
    const { MaterialRecipeSheet } = await server.ssrLoadModule("/src/features/materials/MaterialRecipeSheet.jsx");
    const renderMake = await makeRenderer(server);
    const { LaserSummary } = await server.ssrLoadModule("/src/features/device/LaserRecords.jsx");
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
    const recipe = (props = {}) => renderToStaticMarkup(React.createElement(MaterialRecipeSheet, {
      open: true, materials: SAMPLE_LIBRARY, materialName: "椴木", thicknessKey: "3", mode: "raster",
      ...props,
    }));
    const saveButton = (html) => html.match(/<button[^>]+data-testid="recipe-save-btn"[^>]*>/)?.[0];
    const offline = recipe();
    assert.doesNotMatch(offline, /recipe-save-target-group/);
    assert.doesNotMatch(saveButton(offline), /disabled/);
    const connected = { machine: { registeredMachine: machine, target: machine.target } };
    const online = recipe(connected);
    assert.match(online, /recipe-save-target-group/);
    assert.match(online, /recipe-target-machine/);
    assert.match(online, /recipe-target-library/);
    assert.doesNotMatch(online, /aria-checked="true"/);
    assert.match(saveButton(online), /disabled/);
    const readOnly = recipe({ ...connected, readOnly: true });
    assert.doesNotMatch(readOnly, /recipe-save-target-group|recipe-clear-machine-btn/);
    assert.match(saveButton(readOnly), /disabled/);
    const photo = recipe({ mode: "photo" });
    assert.match(photo, /recipe-photo-need-machine/);
    assert.match(saveButton(photo), /disabled/);
    assert.doesNotMatch(recipe({ ...connected, mode: "photo" }), /recipe-target-library/);


    const showSource = (paramSource) => renderMake("image", { assets: {
      hasRecommendation: true, powerPercent: 40, recommendedFeedRate: 2400, recommendedPasses: 1, paramSource,
    } });
    assert.match(showSource({ kind: "machine", machine_name: "Studio-3020", updated_at: ts }), /这台机器实测 · 12\/13/);
    assert.match(showSource({ kind: "library" }), /通用推荐/);
    const monitorMachine = renderToStaticMarkup(
      React.createElement(LaserSummary, {
        assets: {}, gcodeExport: {},
        workflow: {
          workflow_id: "wf-m-1",
          artifacts: {
            actual_params: { laser_max_power: 400, feed_rate: 2400, passes: 1, power_scale: 1000 },
            param_source: { kind: "machine", machine_name: "Studio-3020", updated_at: ts },
            midtone_gamma: 1.35,
            midtone_gamma_source: "machine",
          },
        },
      }),
    );
    assert.match(monitorMachine, /这台机器实测 · 12\/13/);
    assert.match(monitorMachine, /中间调 1\.35（这台机器实测）/);
    const assets = { recommendedMidtoneGamma: 1.35 };
    const machineImage = renderMake("image", { assets, midtoneTouched: false }, true);
    assert.match(machineImage, /1\.35 · 更深 · 这台机器实测/);
    assert.match(machineImage, /type="range"[^>]*value="1\.35"/);
    assert.doesNotMatch(machineImage, /恢复机器实测/);
    const manual = renderMake("image", { assets, midtoneTouched: true, imageExtras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "1" } }, true);
    assert.match(manual, /1\.00 · 不调整/);
    assert.match(manual, /type="range"[^>]*value="1"/);
    assert.match(manual, /恢复机器实测/);
});


