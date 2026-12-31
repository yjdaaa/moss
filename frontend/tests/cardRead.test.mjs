import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  CARD_CALIBRATIONS_LIST_URL,
  CARD_READ_ERROR_GUIDES,
  buildCardCellMatrix,
  buildCardHighlightOverlays,
  buildCardPhotoSavePayload,
  buildCardRasterSavePayload,
  cardCellHighlightBox,
  computeRectifiedGeometry,
  formatCardReadError,
  formatConfidenceSummary,
  formatRecommendationLine,
  formatTestCardOptionLabel,
  isTouchCameraDevice,
  normalizeCalibrationSummaries,
  resolveEffectiveRecommendations,
  summarizeCardSaveOutcome,
} from "../src/features/materials/cardRead.js";

const FRONTEND_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function makeMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
}

function makeSampleCardLayout() {
  const cells = [];
  const powers = [200, 300, 400, 500, 600];
  const speeds = [800, 1100, 1400, 1700, 2000];
  let num = 1;
  for (let row = 0; row < 5; row += 1) {
    for (let col = 0; col < 5; col += 1) {
      cells.push({
        cell_number: num,
        x_mm: 16 + col * 11,
        y_mm: 24 + row * 11,
        size_mm: 8,
        power: powers[col],
        speed: speeds[row],
      });
      num += 1;
    }
  }
  return {
    width_mm: 86,
    height_mm: 92,
    cells,
    gray_strip: { pixel_size_mm: 0.1 },
  };
}

function makeSampleReading() {
  const layout = makeSampleCardLayout();
  const cells = layout.cells.map((c) => {
    const darkness = Math.min(0.95, Math.max(0.12, (c.power / c.speed) * 1.9));
    return {
      cell_number: c.cell_number,
      power: c.power,
      speed: c.speed,
      darkness: Math.round(darkness * 1000) / 1000,
      uneven: c.cell_number === 5,
    };
  });
  return {
    calibration_id: "cal-20261213-01",
    material: "椴木",
    thickness_mm: 3,
    rectified_image_file: "cal-20261213-01-rectified-abc1234567.png",
    rectified_image_url: "/preview?path=cal-20261213-01-rectified-abc1234567.png",
    source_image_file: "1734000000-card.jpg",
    read_at: 1734080000,
    cells,
    gray_strip: [
      { index: 0, gray: 255, darkness: 0.01 },
      { index: 9, gray: 0, darkness: 0.91 },
    ],
    recommendations: {
      raster: {
        cell_number: 13,
        laser_max_power: 400,
        feed_rate: 1400,
        passes: 1,
        darkness: 0.74,
        met_target: true,
      },
      photo: {
        cell_number: 9,
        laser_max_power: 500,
        feed_rate: 1100,
        passes: 1,
        darkness: 0.86,
        met_target: true,
        midtone_gamma: 1.18,
      },
    },
    warnings: ["拍摄角度偏斜（角偏差 13.0°），读数可能略有偏差"],
    quality: {
      confidence: "medium",
      summary: "定位误差约 0.42 mm，背景均匀度 88%，读卡可用但建议留意警告项",
      midtone_note: "中间调按灰阶条的功率 / 速度标定（功率 S400、速度 1400 mm/min）",
    },
  };
}

test("服务端标定摘要列表规整与选项标签格式化", () => {
  assert.equal(CARD_CALIBRATIONS_LIST_URL, "/api/material-lab/calibrations?test_type=card&limit=10");
  const ts1 = Math.floor(new Date(2026, 11, 13, 14, 5).getTime() / 1000);
  const ts2 = Math.floor(new Date(2026, 11, 13, 15, 20).getTime() / 1000);

  const normalized = normalizeCalibrationSummaries({
    calibrations: [
      {
        calibration_id: "cal-2",
        material: "阳极铝",
        thickness_mm: 2,
        surface_entry: true,
        test_type: "card",
        created_at: ts2,
        status: "prepared",
        has_card_reading: true,
      },
      {
        calibration_id: "cal-1",
        material: "椴木",
        thickness_mm: 3.0,
        surface_entry: false,
        test_type: "card",
        created_at: ts1,
        status: "completed",
        has_card_reading: false,
      },
      // 重复 id 与缺 id 忽略
      { calibration_id: "cal-1", material: "重复项", thickness_mm: 3 },
      { material: "无编号", thickness_mm: 3 },
    ],
  });
  assert.equal(normalized.length, 2);
  assert.equal(normalized[0].calibration_id, "cal-2");
  assert.equal(normalized[0].has_card_reading, true);
  assert.equal(normalized[1].calibration_id, "cal-1");
  assert.equal(normalized[1].has_card_reading, false);

  assert.equal(formatTestCardOptionLabel(normalized[1]), "椴木 · 3 mm · 12/13 14:05");
  assert.equal(formatTestCardOptionLabel(normalized[0]), "阳极铝 · 表面 · 12/13 15:20");
  assert.deepEqual(normalizeCalibrationSummaries(null), []);
});

test("触屏拍照检测：只在手机或粗指针触屏设备启用 capture", () => {
  assert.equal(isTouchCameraDevice({}, { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0)" }), true);
  assert.equal(isTouchCameraDevice({}, { userAgent: "Mozilla/5.0 (Linux; Android 15)" }), true);
  assert.equal(
    isTouchCameraDevice(
      { matchMedia: (q) => ({ matches: q === "(pointer: coarse)" }) },
      { userAgent: "Mozilla/5.0", maxTouchPoints: 5 },
    ),
    true,
  );
  assert.equal(
    isTouchCameraDevice(
      { matchMedia: () => ({ matches: false }) },
      { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", platform: "MacIntel", maxTouchPoints: 0 },
    ),
    false,
  );
});

test("读卡错误码映射：覆盖全部后端错误码并返回原因与重拍建议", () => {
  for (const code of Object.keys(CARD_READ_ERROR_GUIDES)) {
    const out = formatCardReadError(code);
    assert.equal(out.code, code);
    assert.ok(out.title.length > 0, `${code} 须有标题`);
    assert.ok(out.reason.length > 0, `${code} 须有原因`);
    assert.ok(out.advice.length > 0, `${code} 须有重拍建议`);
  }

  const skewed = formatCardReadError("card_too_skewed", "透视变形过大（角偏差 31.2°），请正对拍摄");
  assert.equal(skewed.title, "拍摄角度太斜");
  assert.equal(skewed.reason, "透视变形过大（角偏差 31.2°），请正对拍摄");
  assert.match(skewed.advice, /正上方/);

  const heic = formatCardReadError("card_image_unsupported", "暂不支持 HEIC/HEIF 格式，请把照片存成 JPG 再传");
  assert.match(heic.reason, /HEIC/);
  assert.match(heic.advice, /JPG/);

  const unknown = formatCardReadError("some_new_error", "后端新报错");
  assert.equal(unknown.title, "读卡没有成功");
  assert.equal(unknown.reason, "后端新报错");
  assert.ok(unknown.advice.length > 0);
});

test("摆正图推荐格坐标换算：与后端 px_per_mm 公式一致并正确翻转 Y 轴", () => {
  const layout = makeSampleCardLayout(); // 86 x 92 mm -> 10 px/mm -> 860 x 920 px
  const geom = computeRectifiedGeometry(layout);
  assert.deepEqual(geom, {
    widthMm: 86,
    heightMm: 92,
    pxPerMm: 10,
    rectWidthPx: 860,
    rectHeightPx: 920,
  });

  // 大尺寸测试卡（200x100 mm）按长边 1600 px 封顶 -> 8 px/mm -> 1600 x 800 px
  const bigGeom = computeRectifiedGeometry({ width_mm: 200, height_mm: 100 });
  assert.equal(bigGeom.pxPerMm, 8);
  assert.equal(bigGeom.rectWidthPx, 1600);
  assert.equal(bigGeom.rectHeightPx, 800);

  // 第 1 格位于左下 (x=16, y=24, size=8)：y 翻转后 top_mm = 92 - (24 + 8) = 60 -> 600 px
  const box1 = cardCellHighlightBox(layout, 1);
  assert.equal(box1.xPx, 160);
  assert.equal(box1.yPx, 600);
  assert.equal(box1.widthPx, 80);
  assert.equal(box1.heightPx, 80);
  assert.ok(Math.abs(box1.leftPct - (160 / 860) * 100) < 0.01);
  assert.ok(Math.abs(box1.topPct - (600 / 920) * 100) < 0.01);

  // 第 25 格位于右上 (x=60, y=68, size=8)：top_mm = 92 - 76 = 16 -> 160 px，在图像上方
  const box25 = cardCellHighlightBox(layout, 25);
  assert.ok(box25.topPct < box1.topPct, "更高 y_mm 的格子在摆正图上应靠上");
  assert.ok(box25.leftPct > box1.leftPct, "更大 x_mm 的格子在摆正图上应靠右");

  // 叠加框：不同格生成两条，同格合并为 both，缺布局返回空数组
  const two = buildCardHighlightOverlays(layout, { rasterCellNumber: 13, photoCellNumber: 9 });
  assert.equal(two.length, 2);
  assert.equal(two[0].kind, "raster");
  assert.equal(two[1].kind, "photo");

  const same = buildCardHighlightOverlays(layout, { rasterCellNumber: 13, photoCellNumber: 13 });
  assert.equal(same.length, 1);
  assert.equal(same[0].kind, "both");
  assert.equal(same[0].label, "刻/照");

  assert.deepEqual(buildCardHighlightOverlays(null, { rasterCellNumber: 13, photoCellNumber: 9 }), []);
});

test("5x5 深浅矩阵与人工改选：行序与摆正图一致、完全以后端 met_target 为准", () => {
  const reading = makeSampleReading();
  const cardRecord = {
    rows: 5,
    columns: 5,
    passes: 1,
    fixed: { line_interval_mm: 0.1 },
    card_layout: makeSampleCardLayout(),
  };

  const matrix = buildCardCellMatrix(reading.cells, { cardRecord });
  assert.equal(matrix.colPowers.length, 5);
  assert.deepEqual(matrix.colPowers.map((c) => c.percent), [20, 30, 40, 50, 60]);
  assert.equal(matrix.rows.length, 5);
  assert.equal(matrix.rows[0].speed, 2000);
  assert.equal(matrix.rows[4].speed, 800);
  assert.equal(matrix.rows[4].cells[0].cell_number, 1);
  assert.equal(matrix.rows[0].cells[4].cell_number, 25);

  const base = resolveEffectiveRecommendations(reading, {}, cardRecord);
  assert.equal(base.raster.cell_number, 13);
  assert.equal(base.raster.is_manual_override, false);
  assert.equal(base.raster.met_target, true);
  assert.equal(base.photo.cell_number, 9);
  assert.equal(base.photo.midtone_gamma, 1.18);
  assert.equal(base.photo.line_interval_mm, 0.1);
  assert.equal(formatRecommendationLine(base.raster), "功率 40% · 速度 1400 mm/min · 1 遍（深浅 0.74）");
  assert.equal(
    formatRecommendationLine(base.photo, { includeMidtone: true }),
    "功率 50% · 速度 1100 mm/min · 1 遍（深浅 0.86） · 中间调 1.18",
  );

  // 人工改选雕刻格 #14 与照片格 #4：参数切换且照片保留灰阶条 midtone_gamma；改选 uneven 格 #5 给不均匀提示
  const manual = resolveEffectiveRecommendations(
    reading,
    { rasterCellNumber: 14, photoCellNumber: 4 },
    cardRecord,
  );
  assert.equal(manual.raster.cell_number, 14);
  assert.equal(manual.raster.is_manual_override, true);
  assert.equal(manual.raster.laser_max_power, 500);
  assert.equal(manual.raster.feed_rate, 1400);
  assert.equal(manual.photo.cell_number, 4);
  assert.equal(manual.photo.is_manual_override, true);
  assert.equal(manual.photo.midtone_gamma, 1.18);

  const unevenOverride = resolveEffectiveRecommendations(reading, { rasterCellNumber: 5 }, cardRecord);
  assert.match(unevenOverride.raster.unmet_notice, /烧焦或不均匀/);

  // 严格以后端 met_target 为准：即使 darkness 较低但后端 met_target=true 不误判；后端 met_target=false 时显示接口提示
  const backendControlled = resolveEffectiveRecommendations(
    {
      ...reading,
      recommendations: {
        raster: { ...reading.recommendations.raster, darkness: 0.45, met_target: true },
        photo: { ...reading.recommendations.photo, darkness: 0.61, met_target: false, midtone_gamma: null },
      },
      warnings: ["照片：整体偏浅，建议加大功率或降低速度重烧"],
    },
    {},
    cardRecord,
  );
  assert.equal(backendControlled.raster.met_target, true);
  assert.equal(backendControlled.raster.unmet_notice, "");
  assert.equal(backendControlled.photo.met_target, false);
  assert.equal(backendControlled.photo.unmet_notice, "整体偏浅，建议加大功率或降低速度重烧");
  assert.match(formatRecommendationLine(backendControlled.photo, { includeMidtone: true }), /中间调未标定/);

  const conf = formatConfidenceSummary(reading.quality);
  assert.equal(conf.level, "medium");
  assert.equal(conf.label, "可信度中等");
  assert.match(conf.text, /定位误差/);
});

test("确认保存请求体与结果汇总：照片永不写通用库、雕刻可选同步通用库、部分失败明确拆分提示", () => {
  const rasterOnly = buildCardRasterSavePayload({
    calibrationId: "cal-20261213-01",
    target: "192.168.1.10:23",
    material: "椴木",
    thicknessMm: 3,
    rec: { cell_number: 13 },
    alsoUpdateLibrary: false,
  });
  assert.deepEqual(rasterOnly.payload, {
    calibration_id: "cal-20261213-01",
    cell_number: 13,
    material: "椴木",
    thickness_mm: 3,
    laser_mode: "engrave",
    engraving_mode: "raster",
    save_to: "machine",
    target: "192.168.1.10:23",
  });

  const rasterBothSurface = buildCardRasterSavePayload({
    calibrationId: "cal-20261213-01",
    target: "192.168.1.10:23",
    material: "阳极铝",
    thicknessMm: 2,
    surfaceEntry: true,
    rec: { cell_number: 7 },
    alsoUpdateLibrary: true,
  });
  assert.equal(rasterBothSurface.payload.save_to, "both");
  assert.equal(rasterBothSurface.payload.surface, true);
  assert.equal(rasterBothSurface.payload.thickness_mm, 2);

  // 照片参数永远只存这台机器，绝不带 also_update_library
  const photoMachine = buildCardPhotoSavePayload({
    calibrationId: "cal-20261213-01",
    target: "192.168.1.10:23",
    material: "椴木",
    thicknessMm: 3,
    rec: { laser_max_power: 500, feed_rate: 1100, passes: 1, line_interval_mm: 0.1, midtone_gamma: 1.18 },
  });
  assert.deepEqual(photoMachine.payload, {
    action: "set_material_params",
    target: "192.168.1.10:23",
    material: "椴木",
    thickness_mm: 3,
    mode: "photo",
    params: {
      laser_max_power: 500,
      feed_rate: 1100,
      passes: 1,
      line_interval_mm: 0.1,
      midtone_gamma: 1.18,
    },
    source: "test_card",
    calibration_id: "cal-20261213-01",
  });
  assert.equal("also_update_library" in photoMachine.payload, false);

  const photoSurface = buildCardPhotoSavePayload({
    calibrationId: "cal-20261213-01",
    target: "192.168.1.10:23",
    material: "椴木",
    thicknessMm: 3,
    surfaceEntry: true,
    rec: { laser_max_power: 500, feed_rate: 1100, passes: 2, midtone_gamma: null },
  });
  assert.equal(photoSurface.payload.surface, true);
  assert.equal("thickness_mm" in photoSurface.payload, false);
  assert.equal("midtone_gamma" in photoSurface.payload.params, false);
  assert.equal("also_update_library" in photoSurface.payload, false);

  assert.ok(buildCardRasterSavePayload({ target: "192.168.1.10:23" }).error);
  assert.ok(
    buildCardPhotoSavePayload({
      calibrationId: "cal-1",
      target: "192.168.1.10:23",
      material: "椴木",
      thicknessMm: 3,
      rec: { laser_max_power: 1500, feed_rate: 1000, passes: 1 },
    }).error,
  );

  // 结果汇总：全成功 / 部分成功（雕刻存了照片没存） / 全失败
  const allOk = summarizeCardSaveOutcome({
    machineName: "Studio-3020",
    results: [
      { key: "raster", label: "雕刻参数", ok: true, syncedLibrary: true },
      { key: "photo", label: "照片参数", ok: true, syncedLibrary: false },
    ],
  });
  assert.equal(allOk.tone, "ok");
  assert.equal(allOk.anySaved, true);
  assert.equal(
    allOk.text,
    "已存到 Studio-3020，之后这台机器雕这种材料会自动用这组参数（雕刻参数已同步更新通用推荐）",
  );

  const partial = summarizeCardSaveOutcome({
    machineName: "Studio-3020",
    results: [
      { key: "raster", label: "雕刻参数", ok: true, syncedLibrary: false },
      { key: "photo", label: "照片参数", ok: false, error: "机器离线" },
    ],
  });
  assert.equal(partial.tone, "bad");
  assert.equal(partial.anySaved, true);
  assert.equal(partial.text, "部分保存成功：已保存 雕刻参数；未保存 照片参数（机器离线）");

  const allFail = summarizeCardSaveOutcome({
    machineName: "Studio-3020",
    results: [
      { key: "raster", label: "雕刻参数", ok: false, error: "未登记" },
      { key: "photo", label: "照片参数", ok: false, error: "未登记" },
    ],
  });
  assert.equal(allFail.tone, "bad");
  assert.equal(allFail.anySaved, false);
  assert.equal(allFail.text, "保存没有成功：雕刻参数（未登记）；照片参数（未登记）");
});

test("并入材料试刻后的唯一读卡面板（CardReadPanel）控制区、结果视图渲染及安全守卫", async () => {
  const prevStorage = globalThis.localStorage;
  const storage = makeMemoryStorage({
    "laser-forge-conn-mode": "network",
    "laser-forge-host": "192.168.1.10",
    "laser-forge-telnet-port": "23",
  });
  globalThis.localStorage = storage;

  const server = await getViteSsrServer();
  try {
    const { AiCenterPage } = await server.ssrLoadModule("/src/pages/AiCenterPage.jsx");
    const {
      CardReadHistoryControls,
      CardReadPanel,
    } = await server.ssrLoadModule("/src/features/materials/CardReadPanel.jsx");

    // 1) 设置 → 高级列表不再放综合测试卡和拍照读卡，仅保留机器体检、AI 测试与验收、AI 任务记录
    const listHtml = renderToStaticMarkup(
      React.createElement(AiCenterPage, {
        tool: "",
        voiceEnabled: false,
        connectionStatus: { connected: false },
        onOpenConnection: () => {},
        onNavigate: () => {},
      }),
    );
    assert.doesNotMatch(listHtml, /advanced-card/);
    assert.doesNotMatch(listHtml, /advanced-read/);
    assert.match(listHtml, /advanced-checkup/);
    assert.match(listHtml, /advanced-testing/);
    assert.match(listHtml, /advanced-records/);

    // 2) 历史卡控制区：空态引导去试刻一张、有列表显示选卡/刷新/选照片（桌面不带 capture、触屏带 capture）与拍摄小贴士
    const emptyControlsHtml = renderToStaticMarkup(
      React.createElement(CardReadHistoryControls, {
        calibrations: [],
        listLoaded: true,
        onStartNewCard: () => {},
      }),
    );
    assert.match(emptyControlsHtml, /data-testid="card-read-empty"[\s\S]*?先试刻一张综合测试卡[\s\S]*?去试刻一张/);

    const ts = Math.floor(new Date(2026, 11, 13, 16, 30).getTime() / 1000);
    const listItems = [
      {
        calibration_id: "cal-20261213-01",
        material: "椴木",
        thickness_mm: 3,
        surface_entry: false,
        test_type: "card",
        created_at: ts,
        status: "prepared",
        has_card_reading: false,
      },
    ];
    const desktopControlsHtml = renderToStaticMarkup(
      React.createElement(CardReadHistoryControls, {
        calibrations: listItems,
        listLoaded: true,
        selectedCardId: "cal-20261213-01",
        touchCamera: false,
      }),
    );
    assert.match(desktopControlsHtml, /data-testid="card-read-select"[\s\S]*?椴木 · 3 mm · 12\/13 16:30/);
    assert.match(desktopControlsHtml, /data-testid="card-read-refresh"/);
    assert.match(desktopControlsHtml, /accept="image\/jpeg,image\/png"[^>]*data-testid="card-read-file"/);
    assert.doesNotMatch(desktopControlsHtml, /capture="environment"/, "桌面非触屏环境不得添加 capture 属性");
    assert.match(desktopControlsHtml, /data-testid="card-read-tip"[\s\S]*?正上方拍/);

    const touchControlsHtml = renderToStaticMarkup(
      React.createElement(CardReadHistoryControls, {
        calibrations: listItems,
        listLoaded: true,
        selectedCardId: "cal-20261213-01",
        touchCamera: true,
      }),
    );
    assert.match(touchControlsHtml, /capture="environment"/, "触屏设备应添加 capture=environment");

    const errorControlsHtml = renderToStaticMarkup(
      React.createElement(CardReadHistoryControls, {
        calibrations: [],
        listLoaded: true,
        listError: "网络连接失败",
      }),
    );
    assert.match(errorControlsHtml, /data-testid="card-read-list-error"[\s\S]*?网络连接失败/);
    assert.match(errorControlsHtml, /data-testid="card-read-list-retry"/);

    // 3) 读卡结果三态：已连已登记可保存 / 局域网只读隐藏保存 / 未连接引导连接设备
    const reading = makeSampleReading();
    const cardRecord = { rows: 5, columns: 5, passes: 1, card_layout: makeSampleCardLayout() };
    const makeCardReadState = (patch = {}) => ({
      calibrations: listItems,
      listLoading: false,
      listLoaded: true,
      listError: "",
      selectedCardId: "cal-20261213-01",
      card: cardRecord,
      reading,
      error: null,
      busy: false,
      overrides: {},
      pickTarget: "raster",
      saveRaster: true,
      savePhoto: true,
      alsoUpdateLibrary: false,
      saving: false,
      feedback: null,
      readOnly: false,
      touchCamera: false,
      isCurrentTargetConnected: true,
      registeredMachine: { id: "m-1", display_name: "Studio-3020" },
      machineLabel: "Studio-3020",
      ...patch,
    });

    const savableHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState(),
        onOpenConnection: () => {},
      }),
    );
    assert.match(savableHtml, /class="m-card-read-top"/, "摆正图与推荐/保存区须保持两栏首屏布局");
    assert.match(savableHtml, /data-testid="card-read-rectified-img"/);
    assert.match(savableHtml, /data-kind="raster"/);
    assert.match(savableHtml, /data-kind="photo"/);
    assert.match(savableHtml, /data-testid="card-rec-raster-line"[^>]*>功率 40% · 速度 1400 mm\/min · 1 遍（深浅 0\.74）</);
    assert.match(savableHtml, /data-testid="card-rec-photo-line"[^>]*>功率 50% · 速度 1100 mm\/min · 1 遍（深浅 0\.86） · 中间调 1\.18</);
    assert.match(savableHtml, /data-testid="card-read-warnings"/);
    assert.match(savableHtml, /data-testid="card-read-quality"[\s\S]*?可信度中等/);
    assert.match(savableHtml, /data-testid="card-read-grid"/);
    assert.match(savableHtml, /checked=""[^>]*data-testid="card-save-raster-check"|data-testid="card-save-raster-check"[^>]*checked=""/);
    assert.match(savableHtml, /checked=""[^>]*data-testid="card-save-photo-check"|data-testid="card-save-photo-check"[^>]*checked=""/);
    assert.doesNotMatch(savableHtml, /checked=""[^>]*data-testid="card-save-library-check"|data-testid="card-save-library-check"[^>]*checked=""/);
    assert.match(savableHtml, /涂满参数同时更新通用推荐/);
    assert.match(savableHtml, /data-testid="card-read-save-btn"[\s\S]*?保存到「Studio-3020」/);

    // 嵌入试刻底栏模式（hideInlineSaveButton）：不重复渲染内部蓝色保存按钮，但保留目标机器名与勾选框
    const embeddedSaveHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState(),
        hideInlineSaveButton: true,
      }),
    );
    assert.doesNotMatch(embeddedSaveHtml, /data-testid="card-read-save-btn"/);
    assert.match(embeddedSaveHtml, /data-testid="card-read-target-note"[\s\S]*?Studio-3020/);

    // 取消勾选“保存涂满参数”时，“涂满参数同时更新通用推荐”禁用
    const photoOnlyHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ saveRaster: false, savePhoto: true, alsoUpdateLibrary: true }),
      }),
    );
    assert.match(photoOnlyHtml, /disabled=""[^>]*data-testid="card-save-library-check"|data-testid="card-save-library-check"[^>]*disabled=""/);

    // 缺失照片推荐时：禁用复选框不应仍显示勾选，且取消涂满后保存按钮必须禁用并提示至少勾选一项
    const missingPhotoReading = {
      ...reading,
      recommendations: { raster: reading.recommendations.raster, photo: null },
    };
    const missingPhotoUncheckedHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ reading: missingPhotoReading, saveRaster: false, savePhoto: true }),
      }),
    );
    assert.doesNotMatch(missingPhotoUncheckedHtml, /checked=""[^>]*data-testid="card-save-photo-check"|data-testid="card-save-photo-check"[^>]*checked=""/);
    assert.match(missingPhotoUncheckedHtml, /disabled=""[^>]*data-testid="card-save-photo-check"|data-testid="card-save-photo-check"[^>]*disabled=""/);
    assert.match(missingPhotoUncheckedHtml, /disabled=""[^>]*data-testid="card-read-save-btn"|data-testid="card-read-save-btn"[^>]*disabled=""/);
    assert.match(missingPhotoUncheckedHtml, /请至少勾选一项要保存的参数/);

    const neitherRecHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ reading: { ...reading, recommendations: { raster: null, photo: null } } }),
      }),
    );
    assert.match(neitherRecHtml, /disabled=""[^>]*data-testid="card-read-save-btn"|data-testid="card-read-save-btn"[^>]*disabled=""/);
    assert.match(neitherRecHtml, /请先在下方深浅表点选一格作为推荐/);

    // 保存进行中须锁定选卡、刷新与重选照片控件，防止切卡串写保存反馈
    const savingLockedHtml = renderToStaticMarkup(
      React.createElement(CardReadHistoryControls, {
        calibrations: listItems,
        listLoaded: true,
        selectedCardId: "cal-20261213-01",
        readingBusy: false,
        savingBusy: true,
      }),
    );
    assert.match(savingLockedHtml, /disabled=""[^>]*data-testid="card-read-select"|data-testid="card-read-select"[^>]*disabled=""/);
    assert.match(savingLockedHtml, /disabled=""[^>]*data-testid="card-read-refresh"|data-testid="card-read-refresh"[^>]*disabled=""/);
    assert.match(savingLockedHtml, /disabled=""[^>]*data-testid="card-read-file"|data-testid="card-read-file"[^>]*disabled=""/);

    const readOnlyHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ readOnly: true }),
      }),
    );
    assert.match(readOnlyHtml, /data-testid="card-read-readonly"[\s\S]*?请去电脑上保存/);
    assert.doesNotMatch(readOnlyHtml, /data-testid="card-read-save-btn"/);

    const disconnectedHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ isCurrentTargetConnected: false, registeredMachine: null }),
        onOpenConnection: () => {},
      }),
    );
    assert.match(disconnectedHtml, /data-testid="card-read-need-machine"[\s\S]*?连上这台机器后才能保存/);
    assert.match(disconnectedHtml, /data-testid="card-read-connect"[\s\S]*?连接设备/);
    assert.doesNotMatch(disconnectedHtml, /data-testid="card-read-save-btn"/);

    // 3b) 人工改选 + 未达标提示渲染 + 5×5 表每格含完整 tooltip（含疑似烧焦提示）
    const overrideHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({
          reading: {
            ...reading,
            recommendations: {
              ...reading.recommendations,
              photo: { ...reading.recommendations.photo, darkness: 0.61, met_target: false },
            },
            warnings: ["照片：整体偏浅，建议加大功率或降低速度重烧"],
          },
          overrides: { rasterCellNumber: 14, photoCellNumber: null },
          resetOverride: () => {},
        }),
      }),
    );
    assert.match(overrideHtml, /已手动改选[\s\S]*?恢复推荐/);
    assert.match(overrideHtml, /data-testid="card-rec-photo-unmet"[\s\S]*?整体偏浅，建议加大功率或降低速度重烧/);

    // 缺 card_layout 时提示降级到下方表格高亮
    const noLayoutHtml = renderToStaticMarkup(
      React.createElement(CardReadPanel, {
        cardRead: makeCardReadState({ card: { rows: 5, columns: 5, passes: 1, card_layout: null } }),
      }),
    );
    assert.match(noLayoutHtml, /data-testid="card-read-no-layout-note"[\s\S]*?当前无卡片坐标，已在下方表格高亮推荐格/);

    // 4) 安全守卫：唯一读卡面板与 hook 绝不调用发送或生成接口、不把照片参数同步进通用库
    const cardReadSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/CardReadPanel.jsx"), "utf8");
    const cardReadHookSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/useCardReading.js"), "utf8");
    const cardReadLogicSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/cardRead.js"), "utf8");
    for (const [label, src] of [["CardReadPanel", cardReadSrc], ["useCardReading", cardReadHookSrc]]) {
      assert.doesNotMatch(src, /\/api\/material-lab\/(?:send|preview)/, `${label} 不得直接生成或发送出光`);
      assert.doesNotMatch(src, /\/api\/workflow/, `${label} 不得直接调用工作流发送`);
    }
    assert.doesNotMatch(cardReadLogicSrc, /also_update_library/, "照片参数不得传 also_update_library 覆写通用库");
    assert.doesNotMatch(cardReadLogicSrc, /RASTER_MIN_DARKNESS|PHOTO_MIN_DARKNESS/, "深浅门槛只留后端一处，前端不得重复维护");
  } finally {
    if (prevStorage === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prevStorage;
  }
});

test("F5：读卡下拉展示机器名，保存遇 409 card_machine_mismatch 弹确认后带 confirm_other_machine 重发", () => {
  const summaries = normalizeCalibrationSummaries({
    calibrations: [
      {
        calibration_id: "cal-f5-1",
        material: "椴木",
        thickness_mm: 3,
        surface_entry: false,
        test_type: "card",
        created_at: 1734078600,
        status: "completed",
        has_card_reading: false,
        machine_id: "m-1",
        machine_name: "Studio-3020",
      },
    ],
  });
  assert.equal(summaries[0].machine_id, "m-1");
  assert.equal(summaries[0].machine_name, "Studio-3020");
  const label = formatTestCardOptionLabel(summaries[0]);
  assert.match(label, /^椴木 · 3 mm · .+ · Studio-3020$/, `下拉文案应为 材料 · 厚度 · 时间 · 机器名，实际: ${label}`);

  const cardReadHookSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/useCardReading.js"), "utf8");
  assert.match(cardReadHookSrc, /card_machine_mismatch/, "useCardReading 必须处理 409 card_machine_mismatch");
  assert.match(cardReadHookSrc, /confirm_other_machine:\s*true/, "确认后必须带 confirm_other_machine: true 重发");
  assert.match(cardReadHookSrc, /showConfirm/, "必须使用 appDialog showConfirm 弹窗确认");
});

test("F7：useCardReading 上传读卡照片必须携带 purpose=card 隔离最近上传图片", () => {
  const cardReadHookSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/useCardReading.js"), "utf8");
  assert.match(
    cardReadHookSrc,
    /uploadRawFile\(\s*file,\s*file\.name,\s*\{\s*purpose:\s*"card"\s*\}\s*\)/,
    "读卡上传照片必须传 { purpose: \"card\" }",
  );
});
