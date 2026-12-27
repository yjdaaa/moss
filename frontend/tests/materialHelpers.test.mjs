// 新版材料、试刻与确认提示纯逻辑单元测试（从 materialsHooks.test.mjs 拆出）。
import assert from "node:assert/strict";
import test from "node:test";
import {
  arrangeCellsForBoard,
  buildBorrowedMaterialPayload,
  buildDetailPurposeRows,
  formatSavedTestBurnOutcome,
  resolveMaterialListSource,
} from "../src/features/materials/materialHelpers.js";
import { diffImportedMaterialLibrary } from "../src/features/materials/useMaterialLibrary.js";
import { buildTestBurnConfirmDialog, formatEstimatedDuration } from "../src/features/materials/useTestBurn.js";

const SAMPLE_MATERIALS = {
  椴木: {
    aliases: ["木牌", "basswood"],
    thicknesses: {
      3: {
        engrave: {
          raster: {
            laser_min_power: 15,
            laser_max_power: 450,
            feed_rate: 1800,
            travel_rate: 4200,
            passes: 1,
            pixel_size_mm: 0.1,
            threshold: 132,
            title: "精细木牌",
            notes: "常用浅色椴木",
          },
          outline: {
            laser_min_power: 0,
            laser_max_power: 420,
            feed_rate: 1800,
            travel_rate: 3000,
            passes: 1,
            pixel_size_mm: 0.1,
            threshold: -1,
            notes: "",
          },
        },
        cut: {
          laser_min_power: 0,
          laser_max_power: 850,
          feed_rate: 300,
          travel_rate: 3000,
          passes: 2,
          pixel_size_mm: 0.1,
          threshold: 128,
          notes: "",
        },
      },
    },
  },
  阳极氧化铝: {
    aliases: [],
    thicknesses: {
      surface: {
        engrave: {
          raster: { laser_max_power: 800, feed_rate: 1200, passes: 1, pixel_size_mm: 0.08, notes: "" },
        },
      },
    },
  },
  新松木: {
    aliases: [],
    thicknesses: {
      3: {
        engrave: {
          raster: { laser_max_power: 450, feed_rate: 1800, passes: 1, pixel_size_mm: 0.1, notes: "借用「椴木」参考参数，还没试过" },
        },
      },
    },
  },
};

const REGISTERED_MACHINE = {
  id: "m-1",
  display_name: "工坊 10W",
  target: "192.0.2.10:23",
  addresses: [{ target: "192.0.2.10:23" }],
  laser_class: "diode_low",
  materials: {
    "椴木|3|outline": { laser_max_power: 400, feed_rate: 1900, passes: 1, updated_at: 1735000000 },
  },
};

test("纯逻辑：材料来源三态、详情四行、借用相近参数、格子视觉方向与编号、导入差异与诚实完成汇总", () => {
  // 1. 来源三态按真实数据判断
  assert.deepEqual(resolveMaterialListSource("椴木", SAMPLE_MATERIALS.椴木, REGISTERED_MACHINE), {
    kind: "machine",
    label: "这台机器试过",
  });
  assert.deepEqual(resolveMaterialListSource("椴木", SAMPLE_MATERIALS.椴木, null), {
    kind: "library",
    label: "通用推荐",
  });
  assert.deepEqual(resolveMaterialListSource("新松木", SAMPLE_MATERIALS.新松木, REGISTERED_MACHINE), {
    kind: "untested",
    label: "没试过",
  });

  // 2. 材料详情四行（表面通用隐藏切断）
  const woodRows = buildDetailPurposeRows({
    materialsMap: SAMPLE_MATERIALS,
    materialName: "椴木",
    thicknessKey: "3",
    registeredMachine: REGISTERED_MACHINE,
  });
  assert.deepEqual(woodRows.rows.map((r) => r.mode), ["outline", "raster", "photo", "cut"]);
  assert.equal(woodRows.rows[0].sourceTag, "这台机器试过");
  assert.equal(woodRows.rows[0].valueText, "40% · 1900");
  assert.equal(woodRows.rows[1].sourceTag, "通用推荐");
  const aluRows = buildDetailPurposeRows({
    materialsMap: SAMPLE_MATERIALS,
    materialName: "阳极氧化铝",
    thicknessKey: "surface",
    registeredMachine: REGISTERED_MACHINE,
  });
  assert.deepEqual(aluRows.rows.map((r) => r.mode), ["outline", "raster", "photo"]);

  // 3. 借用相近材料参数带未试过标记
  const borrowed = buildBorrowedMaterialPayload({
    name: "松木",
    thicknessMm: 3,
    sourceMaterialName: "椴木",
    sourceMaterialObj: SAMPLE_MATERIALS.椴木,
  });
  assert.ok(borrowed.payload);
  assert.match(borrowed.payload.notes, /还没试过/);
  assert.equal(borrowed.payload.laser_max_power, 450);

  // 4. 格子方向与板子一致（最大 row 在最上面），编号 cellNumber 和 index 绝对不变
  const cells = [
    { cell_number: 1, row: 1, column: 1, power: 100, speed: 500 },
    { cell_number: 2, row: 1, column: 2, power: 200, speed: 500 },
    { cell_number: 3, row: 2, column: 1, power: 100, speed: 1500 },
    { cell_number: 4, row: 2, column: 2, power: 200, speed: 1500 },
  ];
  const arranged = arrangeCellsForBoard(cells, { rows: 2, columns: 2, testType: "card" });
  assert.deepEqual(arranged.map((r) => r.rowIndex), [2, 1], "第 1 行渲染应为板子上方（row 2）");
  assert.deepEqual(arranged[0].cells.map((c) => c.cellNumber), [3, 4], "编号不变");
  assert.deepEqual(arranged[1].cells.map((c) => c.cellNumber), [1, 2], "底部一行编号仍为 1, 2");
  assert.deepEqual(arranged[0].cells.map((c) => c.index), [2, 3], "原始数组下标不变");

  // 5. 导入差异比对
  const diffMerge = diffImportedMaterialLibrary(
    SAMPLE_MATERIALS,
    { version: 1, materials: { 椴木: {}, 樱桃木: {} } },
    "merge",
  );
  assert.deepEqual(diffMerge.added, ["樱桃木"]);
  assert.deepEqual(diffMerge.updated, ["椴木"]);
  assert.deepEqual(diffMerge.removed, []);

  const diffReplace = diffImportedMaterialLibrary(
    SAMPLE_MATERIALS,
    { version: 1, materials: { 椴木: {}, 樱桃木: {} } },
    "replace",
  );
  assert.deepEqual(diffReplace.removed, ["阳极氧化铝", "新松木"]);

  // 6. 诚实汇总：只写实际更新项
  const doneOne = formatSavedTestBurnOutcome({
    material: "椴木",
    thickness: "3",
    updatedModes: ["涂满"],
    saveTo: "machine",
    machineName: "工坊 10W",
    paramsLine: "48% · 1800",
  });
  assert.match(doneOne.detail, /这次更新了：涂满/);
  assert.doesNotMatch(doneOne.detail, /描边|照片/);

  // 7. 试刻确认框必列全部安全要素；切缝写明会切穿材料
  assert.equal(formatEstimatedDuration(null), "未知");
  const cardDlg = buildTestBurnConfirmDialog({
    preview: {
      test_type: "card",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 82,
      height_mm: 86,
      cell_count: 25,
      power_min: 100,
      power_max: 700,
      speed_min: 600,
      speed_max: 2400,
      time_estimate: { estimated_seconds: 150 },
      warnings: ["高功率可能焦边"],
    },
    targetLabel: "192.0.2.10:23",
    dryRunStatus: { active: true },
  });
  const cardItemMap = Object.fromEntries(cardDlg.items.map((i) => [i.label, i.value]));
  assert.equal(cardItemMap["目标设备"], "192.0.2.10:23");
  assert.equal(cardItemMap["尺寸"], "82 × 86 mm");
  assert.match(cardItemMap["功率范围"], /10% ~ 70%/);
  assert.match(cardItemMap["速度范围"], /600 ~ 2400/);
  assert.equal(cardItemMap["预计时间"], "约 2 分 30 秒");
  assert.match(cardItemMap["空跑状态"], /空跑中/);
  assert.match(cardDlg.warning.text, /护目镜/);
  assert.match(cardDlg.warning.text, /高功率可能焦边/);

  const kerfDlg = buildTestBurnConfirmDialog({
    preview: {
      wizard_pattern: true,
      test_type: "kerf",
      material: "椴木",
      thickness_mm: 3,
      width_mm: 20,
      height_mm: 20,
      square_mm: 20,
      cells: [{ power: 850, speed: 300, passes: 2 }],
      power_min: 850,
      power_max: 850,
      speed_min: 300,
      speed_max: 300,
      time_estimate: { estimated_seconds: 40 },
    },
    targetLabel: "192.0.2.10:23",
  });
  assert.match(kerfDlg.title, /会切穿材料/);
  assert.match(kerfDlg.warning.text, /会切穿材料/);
});
