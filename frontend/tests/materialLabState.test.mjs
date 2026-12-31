import test from "node:test";
import assert from "node:assert/strict";
import * as materialLabMod from "../src/features/materials/materialLabState.js";
import { readPageSource } from "./pageSource.mjs";
import {
  resolveCellEditorValues,
  resolveMatrixModeParams,
  matrixInputSignature,
  isMatrixStale,
  buildMatrixSendRequest,
  buildMatrixConfirmPrompt,
  unwrapImportedMaterialLibrary,
  buildMatrixPreviewPayload,
  axisOptionsForMode,
  modeOptionsForThickness,
  validateMatrixAxes,
  isSurfaceKey,
  thicknessChipLabel,
  matrixPollOutcome,
  matrixSendOutcome,
  powerScaleToPercent,
  percentToPowerScale,
  formatPowerScaleHint,
  DEFAULT_LASER_CLASS,
  LASER_CLASS_OPTIONS,
  normalizeLaserClass,
  laserClassLabel,
  defaultLaserClassForMachine,
  requestMaterialLabIntent,
  takeMaterialLabIntent,
} from "../src/features/materials/materialLabState.js";
import {
  MATERIAL_LIBRARY_CHANNEL,
  notifyMaterialsUpdated,
} from "../src/shared/materials/materialSelectState.js";
import { wizardProgress, wizardStepsForThickness } from "../src/features/materials/calibrationWizard.js";

const SAMPLE_MATERIALS = {
  亚克力: {
    aliases: ["acrylic"],
    thicknesses: {
      "3": {
        engrave: {
          raster: {
            laser_min_power: 0,
            laser_max_power: 340,
            feed_rate: 1600,
            travel_rate: 3000,
            threshold: -1,
            passes: 1,
            pixel_size_mm: 0.1,
            notes: "覆膜雕刻",
          },
        },
      },
    },
  },
  胡桃木: {
    aliases: ["walnut", "黑胡桃"],
    thicknesses: {
      "2": { cut: { laser_min_power: 0, laser_max_power: 700, feed_rate: 420, travel_rate: 3000, threshold: 128, passes: 2, pixel_size_mm: 0.1 } },
      "5": { cut: { laser_min_power: 10, laser_max_power: 920, feed_rate: 240, travel_rate: 3000, threshold: 128, passes: 3, pixel_size_mm: 0.1, notes: "深切三遍" } },
    },
  },
};

test("resolveCellEditorValues 切到未保存模式或空库时不残留上一项脏参数", () => {
  const walnutCut = resolveCellEditorValues(SAMPLE_MATERIALS, "胡桃木", "5", "cut");
  assert.equal(walnutCut.hasSavedCell, true);
  assert.equal(walnutCut.maxPower, 920);
  assert.equal(walnutCut.passes, 3);
  assert.equal(walnutCut.notes, "深切三遍");
  assert.equal(walnutCut.aliases, "walnut, 黑胡桃");

  // 亚克力只有 raster，没有 cut：切到 cut 必须重置干净初始值并清空备注，但保留亚克力自己的别名
  const acrylicCut = resolveCellEditorValues(SAMPLE_MATERIALS, "亚克力", "3", "cut");
  assert.equal(acrylicCut.hasSavedCell, false);
  assert.equal(acrylicCut.notes, "");
  assert.equal(acrylicCut.aliases, "acrylic");
  assert.notEqual(acrylicCut.maxPower, 920);

  // 空库完全重置，不串别名
  const emptyVals = resolveCellEditorValues({}, "", "", "raster");
  assert.equal(emptyVals.hasSavedCell, false);
  assert.equal(emptyVals.aliases, "");
  assert.equal(emptyVals.notes, "");
});

test("标定矩阵模式映射、过期签名、串口/网络发送载荷与开刻确认提示", () => {
  assert.deepEqual(resolveMatrixModeParams("cut"), {
    mode: "cut",
    label: "边缘切割",
    laser_mode: "cut",
    engraving_mode: "",
    matrix_kind: "cut",
  });
  assert.deepEqual(resolveMatrixModeParams("outline"), {
    mode: "outline",
    label: "轮廓扫描",
    laser_mode: "engrave",
    engraving_mode: "outline",
    matrix_kind: "engrave",
  });

  const sig1 = matrixInputSignature({ material: "椴木", thickness: "3", mode: "cut", rows: 4, cols: 4 });
  const sig2 = matrixInputSignature({ material: "椴木", thickness: "5", mode: "cut", rows: 4, cols: 4 });
  assert.equal(isMatrixStale(sig1, sig1), false);
  assert.equal(isMatrixStale(sig1, sig2), true);

  assert.equal(buildMatrixSendRequest({ calibrationId: "", networkHost: "192.168.1.5" }).error, "请先生成测试矩阵");
  assert.equal(buildMatrixSendRequest({ calibrationId: "cal-1", connectionMode: "serial", serialPort: "" }).error, "请先选择或填写 USB 串口号");

  const serialBuilt = buildMatrixSendRequest({
    calibrationId: "cal-1",
    connectionMode: "serial",
    serialPort: "COM5",
    baudrate: 115200,
  });
  assert.deepEqual(serialBuilt.payload, {
    calibration_id: "cal-1",
    confirmed: true,
    connection_mode: "serial",
    port: "COM5",
    baudrate: 115200,
  });

  const netBuilt = buildMatrixSendRequest({
    calibrationId: "cal-2",
    connectionMode: "network",
    networkHost: "192.168.1.88",
    telnetPort: 2323,
  });
  assert.equal(netBuilt.payload.network_telnet_port, 2323);
  assert.equal(netBuilt.targetLabel, "192.168.1.88:2323");

  const prompt = buildMatrixConfirmPrompt({
    preview: { material: "椴木", thickness_mm: 3, width_mm: 60, height_mm: 60, cell_count: 16, power_min: 200, power_max: 800, speed_min: 300, speed_max: 1200 },
    mode: "cut",
    targetLabel: netBuilt.targetLabel,
  });
  assert.match(prompt.message, /192\.168\.1\.88:2323/);
  assert.match(prompt.message, /60\.0 × 60\.0 mm/);
  assert.match(prompt.message, /边缘切割/);
});

test("材料测试载荷：默认功率×速度不变，轴参数、线距测试与表面条目按 LightBurn 对齐", () => {
  // 默认：参数网格、列 = 功率、行 = 速度，旧字段原样保留
  const plain = buildMatrixPreviewPayload({ material: "椴木", thickness: "3", mode: "raster", rows: 4, cols: 4,
    powerMin: 100, powerMax: 500, speedMin: 600, speedMax: 2400 });
  assert.deepEqual(plain.payload, {
    material: "椴木", thickness_mm: 3, laser_mode: "engrave", engraving_mode: "raster", matrix_kind: "engrave",
    labels: true, rows: 4, columns: 4, power_min: 100, power_max: 500, speed_min: 600, speed_max: 2400,
    x_axis: "power", y_axis: "speed",
  });

  // 线距 × 遍数：只在用到时带对应区间
  const axes = buildMatrixPreviewPayload({ material: "椴木", thickness: "3", mode: "raster", xAxis: "interval",
    yAxis: "passes", intervalMin: 0.06, intervalMax: 0.12, passesMin: 1, passesMax: 3, labels: false });
  assert.equal(axes.payload.interval_min_mm, 0.06);
  assert.equal(axes.payload.passes_max, 3);
  assert.equal(axes.payload.labels, false);
  assert.equal("passes_min" in plain.payload, false);

  // 两轴相同、线距用于切割、行列或轴区间删空 NaN 都在前端就拦下，不序列化成 null 静默回退
  assert.match(buildMatrixPreviewPayload({ material: "椴木", xAxis: "speed", yAxis: "speed" }).error, /不同/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", mode: "cut", xAxis: "interval" }).error, /线距/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", rows: NaN, cols: 5 }).error, /行数与列数/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", testType: "interval", intervalCount: NaN }).error, /方块数/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", xAxis: "interval", yAxis: "power", intervalMin: NaN }).error, /线距区间/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", xAxis: "passes", yAxis: "power", passesMin: NaN }).error, /遍数区间/);
  assert.deepEqual(axisOptionsForMode("cut").map((a) => a.id), ["power", "speed", "passes"]);
  assert.equal(validateMatrixAxes({ xAxis: "passes", yAxis: "power", mode: "outline" }).xAxis, "passes");

  // 线距测试：固定 1 行，方块数走 columns
  const interval = buildMatrixPreviewPayload({ material: "椴木", thickness: "3", mode: "raster", testType: "interval",
    intervalMin: 0.08, intervalMax: 0.16, intervalCount: 9 });
  assert.equal(interval.payload.test_type, "interval");
  assert.equal(interval.payload.rows, 1);
  assert.equal(interval.payload.columns, 9);
  assert.equal("x_axis" in interval.payload, false);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", mode: "outline", testType: "interval" }).error, /光栅/);
  assert.match(buildMatrixPreviewPayload({ material: "椴木", testType: "interval", intervalMin: 0.2, intervalMax: 0.1 }).error, /线距区间/);

  // 表面通用条目：带 surface=true，厚度用材料已有的数字厚度兜底；切割不允许
  const surface = buildMatrixPreviewPayload({ material: "椴木", thickness: "surface", fallbackThickness: 5 });
  assert.equal(surface.payload.surface, true);
  assert.equal(surface.payload.thickness_mm, 5);
  assert.ok(buildMatrixPreviewPayload({ material: "椴木", thickness: "surface", mode: "cut" }).error);
  assert.equal(thicknessChipLabel("surface"), "表面");
  assert.equal(thicknessChipLabel("3"), "3 mm");
  assert.equal(isSurfaceKey(" surface "), true);

  // 轴参数变化让旧矩阵过期
  const sigA = matrixInputSignature({ material: "椴木", thickness: "3" });
  const sigB = matrixInputSignature({ material: "椴木", thickness: "3", xAxis: "interval" });
  assert.equal(isMatrixStale(sigA, sigB), true);
  assert.equal(isMatrixStale(sigA, matrixInputSignature({ material: "椴木", thickness: "3" })), false);

  // 开刻确认写明轴参数、加工顺序与标注参数
  const prompt = buildMatrixConfirmPrompt({
    preview: { material: "椴木", thickness_mm: 3, x_axis: "interval", y_axis: "passes", run_order: "risk",
      labels: { enabled: true, power: 200, speed: 3000 }, cell_count: 9 },
    mode: "raster",
    targetLabel: "<device-ip>:23",
  });
  assert.match(prompt.message, /列 = 线距，行 = 遍数/);
  assert.match(prompt.message, /烧蚀风险最低/);
  assert.match(prompt.message, /S200 · 速度 F3000/);
  const intervalPrompt = buildMatrixConfirmPrompt({
    preview: { test_type: "interval", interval_min_mm: 0.08, interval_max_mm: 0.16, surface_entry: true },
    mode: "raster",
  });
  assert.match(intervalPrompt.message, /0\.08 ~ 0\.16 mm/);
  assert.match(intervalPrompt.message, /表面通用/);
});

test("条目标题随参数编辑器读取，未保存时为空", () => {
  const withTitle = resolveCellEditorValues(
    { 椴木: { thicknesses: { surface: { engrave: { raster: { laser_max_power: 260, feed_rate: 2400, title: "浅色照片" } } } } } },
    "椴木",
    "surface",
    "raster",
  );
  assert.equal(withTitle.title, "浅色照片");
  assert.equal(withTitle.hasSavedCell, true);
  assert.equal(resolveCellEditorValues({}, "", "", "raster").title, "");
});

test("导入 JSON 解包与 BroadcastChannel 跨页同步通知", () => {
  const wrapped = unwrapImportedMaterialLibrary({
    params_file: "materials.json",
    library: { version: 1, materials: { 椴木: {}, 亚克力: {} } },
  });
  assert.equal(wrapped.materialCount, 2);
  assert.equal(wrapped.library.version, 1);

  assert.ok(unwrapImportedMaterialLibrary({ version: "1" }).error);

  const posted = [];
  let closed = false;
  class FakeChannel {
    constructor(name) {
      this.name = name;
    }
    postMessage(msg) {
      posted.push({ channel: this.name, msg });
    }
    close() {
      closed = true;
    }
  }
  assert.equal(notifyMaterialsUpdated(FakeChannel), true);
  assert.equal(posted.length, 1);
  assert.equal(posted[0].channel, MATERIAL_LIBRARY_CHANNEL);
  assert.equal(posted[0].msg.type, "materials-updated");
  assert.equal(closed, true);
});

test("标定矩阵发送结果：审批、开始下发、结果未知、拒绝四种转移", () => {
  const built = buildMatrixSendRequest({ calibrationId: "cal-1", connectionMode: "serial", serialPort: "COM3", baudrate: "115200" });

  const approval = matrixSendOutcome({ ok: true, status: 202, data: { success: true, result: { status: "approval_required" } } }, built);
  assert.equal(approval.kind, "approval");
  assert.equal(approval.sendState, null);
  assert.equal(approval.poll, false);

  const sending = matrixSendOutcome(
    { ok: true, status: 200, data: { success: true, result: { send_result: { running: true, total_lines: 40, target: "COM3@115200" } } } },
    built,
  );
  assert.equal(sending.kind, "sending");
  assert.deepEqual(sending.sendState, { status: "sending", lines_sent: 0, total_lines: 40, target: "COM3@115200" });
  assert.equal(sending.poll, true);

  // 网络中断：后端可能已开始加工，必须继续按“发送中”轮询并保留规范目标给急停，不能报失败
  const unknown = matrixSendOutcome({ ok: false, status: 0, data: null }, built);
  assert.equal(unknown.kind, "unknown");
  assert.equal(unknown.sendState.status, "sending");
  assert.equal(unknown.sendState.connectionLost, true);
  assert.equal(unknown.sendState.target, "COM3@115200");
  assert.equal(unknown.poll, true);
  assert.match(unknown.status, /请勿重复发送/);

  const failed = matrixSendOutcome({ ok: false, status: 409, data: { success: false, result: "SHA 不匹配" } }, built);
  assert.equal(failed.kind, "failed");
  assert.equal(failed.sendState, null);
  assert.equal(failed.poll, false);
  assert.equal(failed.status, "发送失败: SHA 不匹配");
});

test("标定矩阵轮询：进度合并、查询失败不算结束、终态停止轮询", () => {
  const previous = { status: "sending", lines_sent: 0, total_lines: 40, target: "COM3@115200", connectionLost: true };
  const lost = matrixPollOutcome(previous, { status: "sending", connectionLost: true }, { ok: false });
  assert.equal(lost.sendState, previous);
  assert.equal(lost.terminal, false);
  assert.match(lost.status, /状态未知/);

  const progress = matrixPollOutcome(
    previous,
    { status: "sending", connectionLost: false, progress: { sent: 10, total: 40 } },
    { ok: true, data: { success: true, result: { send_result: {} } } },
  );
  assert.equal(progress.terminal, false);
  assert.equal(progress.sendState.lines_sent, 10);
  assert.equal(progress.sendState.target, "COM3@115200");
  assert.equal(progress.status, "正在逐行下发 (10/40 行)…");

  const done = matrixPollOutcome(
    progress.sendState,
    { status: "completed", connectionLost: false, progress: { sent: 40, total: 40 } },
    { ok: true, data: { success: true, result: { send_result: { lines_sent: 40, total_lines: 40 } } } },
  );
  assert.equal(done.terminal, true);
  assert.equal(done.sendState.status, "completed");
  assert.match(done.status, /加工完成 \(40\/40 行已确认\)/);

  const cancelled = matrixPollOutcome(
    progress.sendState,
    { status: "cancelled", connectionLost: false },
    { ok: true, data: { success: true, result: { send_result: { error: "用户急停" } } } },
  );
  assert.equal(cancelled.terminal, true);
  assert.equal(cancelled.status, "标定矩阵记录为已取消，请确认设备状态: 用户急停");
});

test("B2 实验室功率 0–100% 与后端 S 值 (0–1000) 换算、S 值提示及全范围往返零漂移", () => {
  // 典型边界：0、42%、100% 与非整数百分比
  assert.equal(powerScaleToPercent(0), 0);
  assert.equal(percentToPowerScale(0), 0);
  assert.equal(powerScaleToPercent(420), 42);
  assert.equal(percentToPowerScale(42), 420);
  assert.equal(powerScaleToPercent(1000), 100);
  assert.equal(percentToPowerScale(100), 1000);

  // 一位小数精确对应整数 S 值
  assert.equal(percentToPowerScale("42.5"), 425);
  assert.equal(powerScaleToPercent(425), 42.5);
  assert.equal(percentToPowerScale(0.1), 1);
  assert.equal(powerScaleToPercent(1), 0.1);
  assert.equal(percentToPowerScale(99.9), 999);
  assert.equal(powerScaleToPercent(999), 99.9);

  // 两位小数（如 35.85% / 33.33%）四舍五入到最近整数 S 值后，再次往返不再发生二次漂移
  const sFrom3585 = percentToPowerScale("35.85");
  assert.equal(sFrom3585, 359);
  assert.equal(powerScaleToPercent(sFrom3585), 35.9);
  assert.equal(percentToPowerScale(powerScaleToPercent(sFrom3585)), sFrom3585);

  const sFrom3333 = percentToPowerScale(33.33);
  assert.equal(sFrom3333, 333);
  assert.equal(powerScaleToPercent(sFrom3333), 33.3);
  assert.equal(percentToPowerScale(powerScaleToPercent(sFrom3333)), sFrom3333);

  // 遍历全部 0..=1000 整数 S 值：S -> % -> S 往返 100% 无损不漂移
  for (let s = 0; s <= 1000; s += 1) {
    const pct = powerScaleToPercent(s);
    assert.equal(percentToPowerScale(pct), s, `S=${s} 经 ${pct}% 往返后不应漂移`);
  }

  // 空串与非法输入返回 NaN；越界输入（如把 45% 误填为 450）不静默钳成 100%，交由校验拦截
  assert.equal(Number.isNaN(percentToPowerScale("")), true);
  assert.equal(Number.isNaN(percentToPowerScale(null)), true);
  assert.equal(percentToPowerScale("450"), 4500);
  assert.match(
    buildMatrixPreviewPayload({ material: "椴木", thickness: "3", powerMin: 100, powerMax: 4500 }).error,
    /0 ~ 100%/,
  );
  assert.match(
    buildMatrixPreviewPayload({ material: "椴木", thickness: "3", powerMin: 700, powerMax: 300 }).error,
    /下限不大于上限/,
  );

  assert.equal(formatPowerScaleHint(420, { withScale: true }), "对应 S420 / 1000");
  assert.equal(formatPowerScaleHint(0, { withScale: false }), "对应 S0");
  assert.equal(formatPowerScaleHint(NaN, { withScale: true }), "对应 S— / 1000");

  // 表面通用条目隐藏边缘切割模式与切缝/偏移向导步，矩阵过期签名忽略未选轴与非线距字段
  assert.deepEqual(modeOptionsForThickness("surface").map((m) => m.id), ["raster", "outline"]);
  assert.deepEqual(modeOptionsForThickness("3").map((m) => m.id), ["raster", "outline", "cut"]);
  assert.deepEqual(wizardStepsForThickness("surface").map((s) => s.id), ["interval", "matrix", "time"]);
  assert.equal(wizardProgress({}, "椴木|surface").total, 3);
  assert.equal(
    matrixInputSignature({ material: "椴木", thickness: "3", mode: "raster", xAxis: "power", yAxis: "passes", speedMin: 400 }),
    matrixInputSignature({ material: "椴木", thickness: "3", mode: "raster", xAxis: "power", yAxis: "passes", speedMin: 2400 }),
    "未选速度轴时改速度区间不应令矩阵过期",
  );
  assert.equal(
    matrixInputSignature({ material: "椴木", thickness: "3", mode: "raster", testType: "interval", powerMin: 100, rows: 3 }),
    matrixInputSignature({ material: "椴木", thickness: "3", mode: "raster", testType: "interval", powerMin: 500, rows: 7 }),
    "线距测试改功率或矩阵行数不应令预览过期",
  );
});

test("校准矩阵列参数与行参数选重自动互换，材料参数面板未保存修改脏状态精准检测", async () => {
  const { isCellEditorDirty, swapMatrixAxis } = await import("../src/features/materials/materialLabState.js");
  assert.deepEqual(swapMatrixAxis("power", "speed", "x", "speed"), { xAxis: "speed", yAxis: "power" });
  assert.deepEqual(swapMatrixAxis("power", "speed", "y", "power"), { xAxis: "speed", yAxis: "power" });
  assert.deepEqual(swapMatrixAxis("power", "speed", "x", "passes"), { xAxis: "passes", yAxis: "speed" });

  const baseline = resolveCellEditorValues(SAMPLE_MATERIALS, "胡桃木", "5", "cut");
  const current = {
    maxPower: baseline.maxPower,
    feedRate: baseline.feedRate,
    passes: baseline.passes,
    pixelSize: baseline.pixelSize,
    aliases: baseline.aliases,
    entryTitle: baseline.title,
    notes: baseline.notes,
  };
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "胡桃木", "5", "cut", current), false);
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "胡桃木", "5", "cut", { ...current, maxPower: 800 }), true);
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "胡桃木", "5", "cut", { ...current, passes: NaN }), true, "退格删空数字框必须标为未保存脏状态");
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "亚克力", "3", "raster", { ...resolveCellEditorValues(SAMPLE_MATERIALS, "亚克力", "3", "raster"), passes: 0 }), true, "遍数填 0 不得被 || 1 吞成未改动");
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "亚克力", "3", "raster", { ...resolveCellEditorValues(SAMPLE_MATERIALS, "亚克力", "3", "raster"), pixelSize: NaN }), true, "光栅线距删空必须标为未保存脏状态");
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "胡桃木", "5", "cut", { ...current, notes: "改一条备注" }), true);
  assert.equal(isCellEditorDirty(SAMPLE_MATERIALS, "胡桃木", "5", "cut", { ...current, aliases: "walnut ,  黑胡桃 " }), false, "仅空格差异不算脏");
});

test("校准矩阵生成前按当前连接目标有效行程估算宽高并拦截超限", async () => {
  const { checkMatrixFitsWorkspace, estimateMatrixDimensionsMm } = await import("../src/features/materials/materialLabState.js");

  const fiveByFive = estimateMatrixDimensionsMm({ testType: "matrix", rows: 5, cols: 5, yAxis: "speed", speedMax: 2500, labels: true });
  assert.equal(checkMatrixFitsWorkspace(fiveByFive, { x_travel_mm: 100, y_travel_mm: 100 }).ok, true);

  const eightByEight = estimateMatrixDimensionsMm({ testType: "matrix", rows: 8, cols: 8, yAxis: "speed", speedMax: 2500, labels: true });
  const over100 = checkMatrixFitsWorkspace(eightByEight, { x_travel_mm: 100, y_travel_mm: 100 });
  assert.equal(over100.ok, false);
  assert.match(over100.error, /^矩阵约 [\d.]+×[\d.]+ mm，超出当前行程 100×100 mm，请减少行列或缩小单元$/);
  assert.equal(checkMatrixFitsWorkspace(eightByEight, { x_travel_mm: 220, y_travel_mm: 220 }).ok, true);

  const interval9 = estimateMatrixDimensionsMm({ testType: "interval", intervalCount: 9, labels: true });
  assert.equal(interval9.widthMm, 104);
  assert.equal(checkMatrixFitsWorkspace(interval9, { x_travel_mm: 100, y_travel_mm: 100 }).ok, false);
  const interval8 = estimateMatrixDimensionsMm({ testType: "interval", intervalCount: 8, labels: true });
  assert.equal(interval8.widthMm, 92);
  assert.equal(checkMatrixFitsWorkspace(interval8, { x_travel_mm: 100, y_travel_mm: 100 }).ok, true);

  const warnPrompt = buildMatrixConfirmPrompt({
    preview: {
      material: "椴木",
      thickness_mm: 3,
      width_mm: 60,
      height_mm: 60,
      cell_count: 16,
      power_min: 100,
      power_max: 600,
      speed_min: 500,
      speed_max: 4500,
      warnings: ["雕刻速度 4500 mm/min 超过固件最大速度 3000 mm/min，固件会自动降速，工时与出光效果会偏离设定"],
    },
    mode: "raster",
    targetLabel: "192.168.1.88:23",
    safetyWarning: "固件未报告行程且软限位未开启，越界不会被拦截",
  });
  assert.equal(warnPrompt.warnings.length, 2);
  assert.match(warnPrompt.message, /⚠️ 风险提示：雕刻速度 4500 mm\/min 超过固件最大速度 3000 mm\/min/);
  assert.match(warnPrompt.message, /⚠️ 风险提示：固件未报告行程且软限位未开启/);

  const built = buildMatrixSendRequest({ calibrationId: "cal-9", connectionMode: "serial", serialPort: "COM3", baudrate: "115200" });
  const sendingWithWarn = matrixSendOutcome(
    {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          send_result: {
            running: true,
            total_lines: 40,
            target: "COM3@115200",
            warnings: ["按当前机械坐标估算，X 轴预计走到 -110.0 ~ -20.0 mm（机械坐标范围 -100 ~ 0 mm），可能撞到行程尽头，请核对起点位置"],
          },
        },
      },
    },
    built,
  );
  assert.equal(sendingWithWarn.sendState.warnings.length, 1);
  assert.match(sendingWithWarn.status, /⚠️ 按当前机械坐标估算/);
});

test("综合测试卡（r108 2b）：激光器类型选项与默认值、请求构造、尺寸估算、确认文案与一次性跳转意图", async () => {
  const { checkMatrixFitsWorkspace, estimateMatrixDimensionsMm } = await import("../src/features/materials/materialLabState.js");

  // 1. 激光器类型选项与名册默认值
  assert.equal(DEFAULT_LASER_CLASS, "diode_low");
  assert.deepEqual(
    LASER_CLASS_OPTIONS.map((o) => [o.id, o.label]),
    [
      ["diode_low", "二极管 5–10W"],
      ["diode_high", "二极管 20W 以上"],
      ["co2", "CO2 激光管"],
    ],
  );
  assert.equal(normalizeLaserClass(" CO2 "), "co2");
  assert.equal(normalizeLaserClass("fiber"), "diode_low");
  assert.equal(laserClassLabel("diode_high"), "二极管 20W 以上");

  const registry = {
    machines: [
      {
        id: "m-1",
        display_name: "Bench-CO2",
        laser_class: "co2",
        addresses: [{ target: "10.0.0.12:23", kind: "network", last_seen_at: 100 }],
      },
      {
        id: "m-2",
        display_name: "Bench-Plain",
        addresses: [{ target: "COM4@115200", kind: "serial", last_seen_at: 200 }],
      },
    ],
  };
  assert.equal(defaultLaserClassForMachine(registry, "10.0.0.12:23"), "co2");
  assert.equal(defaultLaserClassForMachine(registry, "com4@115200"), "diode_low");
  assert.equal(defaultLaserClassForMachine(registry, "10.0.0.99:23"), "diode_low");
  assert.equal(defaultLaserClassForMachine(null, "10.0.0.12:23"), "diode_low");

  // 2. 请求体构造：带 test_type=card 与 laser_class，不带固定功率/速度区间以让后端按激光器类型自动算区间
  const built = buildMatrixPreviewPayload({
    material: "椴木",
    thickness: "3",
    mode: "raster",
    testType: "card",
    laserClass: "diode_high",
    rows: 5,
    cols: 5,
    labels: true,
  });
  assert.deepEqual(built.payload, {
    material: "椴木",
    thickness_mm: 3,
    laser_mode: "engrave",
    engraving_mode: "raster",
    matrix_kind: "engrave",
    labels: true,
    test_type: "card",
    laser_class: "diode_high",
    rows: 5,
    columns: 5,
  });
  assert.equal("power_min" in built.payload, false);
  assert.equal("speed_max" in built.payload, false);

  // 表面通用条目支持综合测试卡；非光栅模式被拦截；行列越界被拦截
  const surfaceCard = buildMatrixPreviewPayload({
    material: "椴木",
    thickness: "surface",
    fallbackThickness: 3,
    mode: "raster",
    testType: "card",
    laserClass: "co2",
  });
  assert.equal(surfaceCard.payload.surface, true);
  assert.equal(surfaceCard.payload.laser_class, "co2");
  assert.match(
    buildMatrixPreviewPayload({ material: "椴木", mode: "cut", testType: "card" }).error,
    /光栅/,
  );
  assert.match(
    buildMatrixPreviewPayload({ material: "椴木", mode: "outline", testType: "card" }).error,
    /光栅/,
  );
  assert.match(
    buildMatrixPreviewPayload({ material: "椴木", mode: "raster", testType: "card", rows: 0 }).error,
    /行数与列数/,
  );

  // 4. 过期签名：改激光器类型或行列令综合测试卡过期，改未用的线距/功率输入框不误过期
  const cardSigA = matrixInputSignature({ material: "椴木", thickness: "3", testType: "card", laserClass: "diode_low", rows: 5, cols: 5 });
  const cardSigB = matrixInputSignature({ material: "椴木", thickness: "3", testType: "card", laserClass: "co2", rows: 5, cols: 5 });
  const cardSigSame = matrixInputSignature({ material: "椴木", thickness: "3", testType: "card", laserClass: "diode_low", rows: 5, cols: 5, powerMin: 300, intervalMin: 0.2 });
  assert.equal(isMatrixStale(cardSigA, cardSigB), true);
  assert.equal(isMatrixStale(cardSigA, cardSigSame), false);

  // 5. 尺寸估算与超限提示：默认 5×5 卡落在 100×100 mm 内，8×8 触发综合测试卡超限提示
  const card5x5 = estimateMatrixDimensionsMm({ testType: "card", rows: 5, cols: 5, labels: true });
  assert.equal(checkMatrixFitsWorkspace(card5x5, { x_travel_mm: 100, y_travel_mm: 100 }, { testType: "card" }).ok, true);
  const card8x8 = estimateMatrixDimensionsMm({ testType: "card", rows: 8, cols: 8, labels: true });
  const overCard = checkMatrixFitsWorkspace(card8x8, { x_travel_mm: 100, y_travel_mm: 100 }, { testType: "card" });
  assert.equal(overCard.ok, false);
  assert.match(overCard.error, /^综合测试卡约 /);

  // 6. 预览说明与确认框文案写明综合测试卡与三部分内容
  const cardPreview = {
    material: "椴木",
    thickness_mm: 3,
    test_type: "card",
    laser_class: "co2",
    width_mm: 81,
    height_mm: 84,
    cell_count: 25,
    power_min: 84,
    power_max: 294,
    speed_min: 2700,
    speed_max: 7200,
    run_order: "risk",
    labels: { enabled: true, power: 84, speed: 4000 },
    card_layout: {
      width_mm: 81,
      height_mm: 84,
      gray_strip: { steps: Array.from({ length: 10 }, (_, i) => ({ index: i })) },
    },
  };

  const confirm = buildMatrixConfirmPrompt({
    preview: cardPreview,
    mode: "raster",
    targetLabel: "<device-ip>:23",
  });
  assert.match(confirm.title, /综合测试卡/);
  assert.match(confirm.message, /综合测试卡（CO2 激光管）/);
  assert.match(confirm.message, /10 级抖动灰阶条/);
  assert.match(confirm.message, /四角定位标记/);

  // 7. 一次性跨页跳转意图：写入后读一次返回意图并立即清除，第二次读为 null
  const storeMap = new Map();
  const fakeStorage = {
    getItem: (k) => (storeMap.has(k) ? storeMap.get(k) : null),
    setItem: (k, v) => storeMap.set(k, String(v)),
    removeItem: (k) => storeMap.delete(k),
  };
  requestMaterialLabIntent({ testType: "card", laserClass: "diode_high" }, fakeStorage);
  assert.deepEqual(takeMaterialLabIntent(fakeStorage), { testType: "card", laserClass: "diode_high" });
  assert.equal(takeMaterialLabIntent(fakeStorage), null, "跳转意图读取一次后必须清除");
  requestMaterialLabIntent({ testType: "unknown" }, fakeStorage);
  assert.equal(takeMaterialLabIntent(fakeStorage), null);
});

test("A2-6：标定矩阵与向导图案签名纳入有效幅面、运动参数、填充设置与连接目标，试刻按有效幅面复核", async () => {
  const baseCtx = {
    workArea: "100x100",
    motionSig: '{"machine_motion":{"x_accel_mm_s2":1000}}',
    fillSig: "fill:default",
    targetKey: "network:10.0.0.10:23",
  };
  for (const testType of ["matrix", "interval", "card"]) {
    const base = matrixInputSignature({ material: "椴木", thickness: "3", testType, ...baseCtx });
    assert.equal(
      isMatrixStale(base, matrixInputSignature({ material: "椴木", thickness: "3", testType, ...baseCtx, workArea: "300x200" })),
      true,
      `${testType}: 有效幅面变化必须标过期`,
    );
    assert.equal(
      isMatrixStale(
        base,
        matrixInputSignature({
          material: "椴木",
          thickness: "3",
          testType,
          ...baseCtx,
          motionSig: '{"machine_motion":{"x_accel_mm_s2":2500}}',
        }),
      ),
      true,
      `${testType}: 运动参数 / 加速度变化必须标过期`,
    );
    assert.equal(
      isMatrixStale(base, matrixInputSignature({ material: "椴木", thickness: "3", testType, ...baseCtx, fillSig: "fill:changed" })),
      true,
      `${testType}: 填充 / 扫描设置变化必须标过期`,
    );
    assert.equal(
      isMatrixStale(
        base,
        matrixInputSignature({ material: "椴木", thickness: "3", testType, ...baseCtx, targetKey: "serial:COM3:115200" }),
      ),
      true,
      `${testType}: 切换连接目标必须标过期`,
    );
  }

  assert.equal(typeof materialLabMod.wizardPatternContextSignature, "function");
  assert.equal(typeof materialLabMod.isWizardPatternStale, "function");
  const { wizardPatternContextSignature, isWizardPatternStale } = materialLabMod;
  const pat = { wizard_pattern: true, material: "椴木", thickness_mm: 3 };
  const ctxA = wizardPatternContextSignature(baseCtx);
  assert.equal(
    isWizardPatternStale({ pattern: pat, material: "椴木", thickness: "3", savedContextSig: ctxA, currentContextSig: ctxA }),
    false,
  );
  for (const [label, patch] of [
    ["幅面", { workArea: "300x200" }],
    ["运动参数", { motionSig: '{"machine_motion":{"x_accel_mm_s2":2500}}' }],
    ["填充设置", { fillSig: "fill:changed" }],
    ["连接目标", { targetKey: "serial:COM3:115200" }],
  ]) {
    const ctxB = wizardPatternContextSignature({ ...baseCtx, ...patch });
    assert.equal(
      isWizardPatternStale({ pattern: pat, material: "椴木", thickness: "3", savedContextSig: ctxA, currentContextSig: ctxB }),
      true,
      `向导图案在${label}变化后必须标过期`,
    );
  }

  const testBurnSrc = readPageSource("features/materials/useTestBurn.js");
  assert.match(testBurnSrc, /wizardPatternContextSignature/);
  assert.match(testBurnSrc, /isWizardPatternStale/);
  assert.match(testBurnSrc, /checkMatrixFitsWorkspace\(estimatedDims, effectiveWorkspaceLimits/);
  assert.match(testBurnSrc, /work_area_width_mm: effectiveWorkspaceLimits\.x_travel_mm/);
  assert.match(testBurnSrc, /work_area_height_mm: effectiveWorkspaceLimits\.y_travel_mm/);
  assert.match(testBurnSrc, /if \(isCurrentSendStale\(\)\)/, "确认后需再次核对当前参数");
});

test("B-3：套用最近工作流映射真实线距/阈值并清空条目标题与备注", () => {
  assert.equal(typeof materialLabMod.recentWorkflowToEditorState, "function");
  const mapped = materialLabMod.recentWorkflowToEditorState(
    {
      material: "椴木",
      thickness_mm: 3,
      laser_mode: "engrave",
      engraving_mode: "raster",
      params: {
        laser_min_power: 0,
        laser_max_power: 550,
        feed_rate: 1600,
        travel_rate: 3000,
        passes: 2,
        pixel_size_mm: 0.08,
        threshold: 142,
      },
    },
    {
      materials: { 椴木: { aliases: ["椴木板", "basswood"] } },
      fallbackMaterial: "胡桃木",
      fallbackThickness: "5",
    },
  );
  assert.equal(mapped.material, "椴木");
  assert.equal(mapped.thickness, "3");
  assert.equal(mapped.mode, "raster");
  assert.equal(mapped.aliases, "椴木板, basswood");
  assert.equal(mapped.entryTitle, "");
  assert.equal(mapped.notes, "");
  assert.equal(mapped.hasSavedCell, false);
  assert.deepEqual(mapped.params, {
    minPower: 0,
    maxPower: 550,
    feedRate: 1600,
    travelRate: 3000,
    passes: 2,
    pixelSize: 0.08,
    threshold: 142,
  });

  // useMaterialCell.applyRecent 必须清空 entryTitle，避免残留上一条目的标题
  const cellSrc = readPageSource("features/materials/useMaterialCell.js");
  const recentBlock = cellSrc.slice(cellSrc.indexOf("const applyRecent = useCallback("));
  assert.match(recentBlock, /recentWorkflowToEditorState/);
  assert.match(recentBlock, /setEntryTitle\(/);
});

test("F6：未连接当前目标时，工作台、画板与材料实验室不带 target、不展示机器来源且不套用旧机激光器类型", () => {
  const workbenchAssets = readPageSource("shared/workbench/useWorkbenchAssets.js");
  const drawMaterials = readPageSource("features/draw/useDrawMaterials.js");
  const testBurnSrc = readPageSource("features/materials/useTestBurn.js");
  assert.match(
    workbenchAssets,
    /target:\s*isCurrentTargetConnected\s*\?\s*currentTarget\s*:\s*""/,
    "useWorkbenchAssets 只应在 isCurrentTargetConnected 时携带 target",
  );
  assert.match(
    drawMaterials,
    /isCurrentTargetConnected\s*&&\s*currentTarget/,
    "useDrawMaterials 只应在 isCurrentTargetConnected 时携带 target",
  );
  assert.match(
    testBurnSrc,
    /if\s*\(\s*!isCurrentTargetConnected\s*\)\s*\{[\s\S]*?setMatrixLaserClass\(/,
    "useTestBurn 未连接时不得保留旧机激光器类型预设",
  );
  assert.match(
    testBurnSrc,
    /isCurrentTargetConnected\s*\?\s*drawConnectionPayload\(labConnectionFormRef\.current\)\s*:\s*\{\}/,
    "useTestBurn 未连接时预览载荷不附带旧连接目标",
  );
});

test("试刻顶部状态提示：仅结构化正常进行中/过期就绪态隐藏，未确认停止、断联、未知态与未见过文案一律显示", async () => {
  const { shouldShowTestBurnStatusWarn, resolveTestBurnStatusTone } = await import(
    "../src/features/materials/testBurnSession.js"
  );
  const { createInitialLabMatrixState, labMatrixReducer } = await import(
    "../src/features/materials/lab/useLabMatrixState.js"
  );

  // 1. 正常进行中（step 1 + sending_normal + running 状态 + 无异常标记）不重复显示顶部横幅
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 1,
      matrixStatus: "正在试刻（168 / 400 行）…",
      matrixStatusKind: "sending_normal",
      matrixSendState: { status: "sending", lines_sent: 168, total_lines: 400 },
    }),
    false,
    "正常进行中下方已有进度区，顶部不重复显示",
  );

  // 2. 未确认停止（无论措辞如何变化，如“停止请求未确认”“没收到机器回应”）必须显示
  for (const msg of ["停止请求未确认", "没收到机器回应", "请到机旁核实当前位置"]) {
    assert.equal(
      shouldShowTestBurnStatusWarn({
        step: 1,
        matrixStatus: msg,
        matrixStatusKind: "manual",
        matrixSendState: { status: "sending", lines_sent: 168, total_lines: 400 },
      }),
      true,
      `未确认停止/手工文案「${msg}」必须显示`,
    );
  }

  // 3. 断联必须显示（即使 matrixStatusKind 误传为 sending_normal）
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 1,
      matrixStatus: "正在重新确认设备",
      matrixStatusKind: "sending_normal",
      matrixSendState: { status: "sending", lines_sent: 50, total_lines: 400, connectionLost: true },
    }),
    true,
    "断联态必须显示",
  );
  assert.equal(
    resolveTestBurnStatusTone({ matrixStatusKind: "sending_normal", matrixSendState: { connectionLost: true } }),
    "error",
  );

  // 4. 未知状态 / 拿不到明确结构化状态时一律默认显示
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 1,
      matrixStatus: "一条从未见过的外部提示文案",
      matrixStatusKind: "",
      matrixSendState: null,
    }),
    true,
    "拿不到明确结构化状态时必须默认显示",
  );
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 1,
      matrixStatus: "当前状态待确认",
      matrixStatusKind: "sending_normal",
      matrixSendState: { status: "unknown" },
    }),
    true,
    "sendState.status=unknown 必须显示",
  );
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 2,
      matrixStatus: "一条从未见过的新提示",
      matrixStatusKind: "manual",
      matrixSendState: { status: "completed" },
      hasCardReading: true,
    }),
    true,
    "第 3 步即使已读卡，非普通完成态的未见过文案也必须显示",
  );
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 2,
      matrixStatus: "刻好了，挑一格最好看的",
      matrixStatusKind: "completed",
      matrixSendState: { status: "completed" },
      hasCardReading: false,
    }),
    true,
    "第 3 步未读卡时正常完成提示继续显示",
  );
  assert.equal(
    shouldShowTestBurnStatusWarn({
      step: 2,
      matrixStatus: "刻好了，挑一格最好看的",
      matrixStatusKind: "completed",
      matrixSendState: { status: "completed" },
      hasCardReading: true,
    }),
    false,
    "第 3 步拍照读卡出结果后隐藏普通完成提示",
  );

  // 5. 源头清理 CLEAR_READY_STATUS：只清纯就绪态 preview_ready，绝不抹掉停止、断联、失败或手工信息
  const init = createInitialLabMatrixState();
  const readyState = labMatrixReducer(init, {
    type: "APPLY_PREVIEW_GENERATED",
    calibrationId: "cal-1",
    preview: { calibration_id: "cal-1", warnings: [] },
    matrixSignature: "sig-1",
    status: "综合测试卡准备好了，放好材料就能开始",
  });
  assert.equal(readyState.matrixStatusKind, "preview_ready");
  const clearedReady = labMatrixReducer(readyState, { type: "CLEAR_READY_STATUS" });
  assert.equal(clearedReady.matrixStatus, "", "纯就绪提示应在切步/开始读卡时从源头清掉");

  const stopState = labMatrixReducer(readyState, {
    type: "SET_STATUS",
    status: "停止请求未确认",
  });
  assert.equal(labMatrixReducer(stopState, { type: "CLEAR_READY_STATUS" }).matrixStatus, "停止请求未确认", "清理绝不得抹掉停止信息");

  const lostState = labMatrixReducer(readyState, {
    type: "APPLY_POLL_RESULT",
    jobState: { status: "sending", connectionLost: true },
    outcome: {
      sendState: { status: "sending", lines_sent: 10, total_lines: 100 },
      status: "没收到机器回应",
      terminal: false,
    },
  });
  assert.equal(lostState.matrixStatusKind, "alert");
  assert.equal(lostState.matrixSendState.connectionLost, true);
  assert.equal(labMatrixReducer(lostState, { type: "CLEAR_READY_STATUS" }).matrixStatus, "没收到机器回应", "清理绝不得抹掉断联信息");

  const failedState = labMatrixReducer(readyState, {
    type: "APPLY_SEND_OUTCOME",
    outcome: { kind: "failed", sendState: { status: "failed", error: "door open" }, status: "没能开始试刻：门开了" },
  });
  assert.equal(failedState.matrixStatusKind, "error");
  assert.equal(labMatrixReducer(failedState, { type: "CLEAR_READY_STATUS" }).matrixStatus, "没能开始试刻：门开了", "清理绝不得抹掉失败信息");
});

test("B-08：试刻第 3 步底栏主保存按钮严格区分读卡推荐与手动选格，切换方式绝不混存", async () => {
  const { resolveTestBurnStep2SaveAction } = await import("../src/features/materials/testBurnSession.js");

  // 1. 读卡未出结果：始终走手动选格，未选格禁用，选格后写明具体格号
  const manualEmpty = resolveTestBurnStep2SaveAction({
    isCardTest: true,
    pickMode: "manual",
    hasCardReading: false,
    pickedCellIndex: null,
  });
  assert.equal(manualEmpty.mode, "manual");
  assert.equal(manualEmpty.visible, true);
  assert.equal(manualEmpty.disabled, true);
  assert.equal(manualEmpty.label, "保存选中的格子");
  assert.equal(manualEmpty.testId, "test-burn-save-cell-btn");

  const manualPicked = resolveTestBurnStep2SaveAction({
    isCardTest: true,
    pickMode: "manual",
    hasCardReading: false,
    pickedCellIndex: 12,
  });
  assert.equal(manualPicked.mode, "manual");
  assert.equal(manualPicked.disabled, false);
  assert.equal(manualPicked.label, "保存选中的第 #13 格");

  // 2. 读卡出结果且处于读卡方式：只保存读卡推荐并写明保存的项，即使此前手动点过格子也不串
  const cardReady = resolveTestBurnStep2SaveAction({
    isCardTest: true,
    pickMode: "card",
    hasCardReading: true,
    cardCanSave: true,
    cardNothingChecked: false,
    cardSaveLabels: ["涂满", "照片"],
    pickedCellIndex: 12,
  });
  assert.equal(cardReady.mode, "card");
  assert.equal(cardReady.visible, true);
  assert.equal(cardReady.disabled, false);
  assert.equal(cardReady.label, "保存读卡推荐（涂满、照片）");
  assert.equal(cardReady.testId, "card-read-save-btn");

  // 3. 切回手动选格方式：即使有读卡结果，按钮立即切回手动格保存且文案明确
  const switchedManual = resolveTestBurnStep2SaveAction({
    isCardTest: true,
    pickMode: "manual",
    hasCardReading: true,
    cardCanSave: true,
    cardSaveLabels: ["涂满", "照片"],
    pickedCellIndex: 7,
  });
  assert.equal(switchedManual.mode, "manual");
  assert.equal(switchedManual.label, "保存选中的第 #8 格");
  assert.equal(switchedManual.testId, "test-burn-save-cell-btn");

  // 4. 读卡一项未勾选时禁用保存，未连机/只读时隐藏主保存按钮
  const cardUnchecked = resolveTestBurnStep2SaveAction({
    historyMode: true,
    hasCardReading: true,
    cardCanSave: true,
    cardNothingChecked: true,
    cardSaveLabels: [],
  });
  assert.equal(cardUnchecked.mode, "card");
  assert.equal(cardUnchecked.visible, true);
  assert.equal(cardUnchecked.disabled, true);
  assert.equal(cardUnchecked.label, "保存读卡推荐");

  const cardDisconnected = resolveTestBurnStep2SaveAction({
    historyMode: true,
    hasCardReading: true,
    cardCanSave: false,
  });
  assert.equal(cardDisconnected.mode, "card");
  assert.equal(cardDisconnected.visible, false);

  // 5. 只读连接禁止手动选格保存
  const manualReadOnly = resolveTestBurnStep2SaveAction({
    isCardTest: false,
    pickedCellIndex: 3,
    readOnly: true,
  });
  assert.equal(manualReadOnly.mode, "manual");
  assert.equal(manualReadOnly.disabled, true);
});

test("B-09：FineCalibrationPage 支持带入初始材料与厚度（含浮点等价键与表面条目）及按来源显示返回文案", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { getViteSsrServer } = await import("./_viteSsr.mjs");
  const server = await getViteSsrServer();
  const { FineCalibrationPage } = await server.ssrLoadModule("/src/features/materials/FineCalibrationPage.jsx");

  const library = {
    ready: true,
    loaded: true,
    error: "",
    readOnly: false,
    materials: {
      椴木: { thicknesses: { "3.0": {}, "5.0": {} } },
      亚克力: { thicknesses: { "3.0": {}, "5": {} } },
      阳极氧化铝: { thicknesses: { surface: {} } },
    },
  };
  const machine = { connected: false, registeredMachine: null, target: "", form: {}, limits: {} };
  const testBurn = { matrixPreview: null, generateWizardPattern: () => {} };

  const fromMaterialsHtml = renderToStaticMarkup(
    React.createElement(FineCalibrationPage, {
      embedded: true,
      initialMaterial: "亚克力",
      initialThickness: "3",
      backLabel: "材料",
      onBack: () => {},
      library,
      machine,
      testBurn,
    }),
  );
  assert.match(fromMaterialsHtml, /data-cal-material="亚克力"/);
  assert.match(fromMaterialsHtml, /data-cal-thickness="3\.0"/, "传入 3 应匹配材料库中的 3.0 厚度键");
  assert.match(fromMaterialsHtml, /data-testid="fine-cal-back"[^>]*>[\s\S]*?材料/);

  const fromLaserDefaultHtml = renderToStaticMarkup(
    React.createElement(FineCalibrationPage, {
      embedded: true,
      initialMaterial: "阳极氧化铝",
      initialThickness: "surface",
      onBack: () => {},
      library,
      machine,
      testBurn,
    }),
  );
  assert.match(fromLaserDefaultHtml, /data-cal-material="阳极氧化铝"/);
  assert.match(fromLaserDefaultHtml, /data-cal-thickness="surface"/);
  assert.match(fromLaserDefaultHtml, /data-testid="fine-cal-back"[^>]*>[\s\S]*?雕刻机/, "默认返回文案归雕刻机");
});
