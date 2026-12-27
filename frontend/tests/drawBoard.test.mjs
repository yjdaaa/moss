import test from "node:test";
import assert from "node:assert/strict";
import {
  BOARD_OVERFLOW_MESSAGE,
  DEFAULT_BOARD_HEIGHT_MM,
  DEFAULT_BOARD_WIDTH_MM,
  DRAW_BOARD_KEY,
  MAX_BOARD_MM,
  MIN_DRAG_BOARD_MM,
  boardSceneRect,
  boardScreenRect,
  computeBoardBarLayout,
  computeInitialBoardCenter,
  defaultDrawBoard,
  formatBoardMm,
  isPatternOutsideBoard,
  nudgeBoardPosition,
  nudgeBoardSize,
  parseDrawBoard,
  readDrawBoard,
  resizeBoardFromCorner,
  resolveDrawBoardScale,
  selectBoardPatternElements,
  serializeDrawBoard,
  validateBoardDimensionMm,
  writeDrawBoard,
} from "../src/features/draw/drawBoard.js";
import { computeFitViewport, fitDrawContent } from "../src/features/draw/fitDrawContent.js";
import { SVG_CANVAS_PX_PER_MM } from "../src/shared/engrave/svgImport.js";

function rect(id, x, y, width, height, extra = {}) {
  return {
    id,
    type: "rectangle",
    x,
    y,
    width,
    height,
    angle: 0,
    isDeleted: false,
    ...extra,
  };
}

function svgEl(id, x, y, widthMm, heightMm, unitMm = 1 / SVG_CANVAS_PX_PER_MM) {
  return {
    id,
    type: "image",
    x,
    y,
    width: widthMm / unitMm,
    height: heightMm / unitMm,
    angle: 0,
    isDeleted: false,
    customData: {
      moss_vector: { version: 1, canvas_mm_per_unit: unitMm, size: [widthMm, heightMm], paths: [] },
    },
  };
}

function photoEl(id, x, y, width, height) {
  return {
    id,
    type: "image",
    x,
    y,
    width,
    height,
    angle: 0,
    isDeleted: false,
    fileId: `file-${id}`,
  };
}

function refEl(id, x, y, width, height, temporary = true) {
  return {
    id,
    type: "image",
    x,
    y,
    width,
    height,
    angle: 0,
    isDeleted: false,
    customData: { moss_reference: true, ...(temporary ? { temporary: true } : {}) },
  };
}

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
}

test("比例换算：空画布按 4 单位/mm，参考底图不算图案", () => {
  const empty = resolveDrawBoardScale({ elements: [] });
  assert.equal(empty.pxPerMm, SVG_CANVAS_PX_PER_MM);
  assert.equal(empty.patternBounds, null);
  assert.equal(empty.source, "empty");

  const onlyRef = resolveDrawBoardScale({
    elements: [refEl("r1", -500, -500, 1200, 900, true), refEl("r2", 0, 0, 800, 600, false)],
  });
  assert.equal(onlyRef.pxPerMm, SVG_CANVAS_PX_PER_MM);
  assert.equal(onlyRef.patternBounds, null);
});

test("比例换算：只填宽、只填高、宽高都填时，屏幕上 图案:板子 严格等于 成品:材料", () => {
  const els = [rect("r1", 100, 50, 200, 100)];
  const board = { widthMm: 100, heightMm: 80, cx: 200, cy: 100, locked: false };

  // 只填宽 = 50 mm -> 成品 50 × 25 mm；图案宽 / 板子宽 必须 = 50 / 100 = 0.5
  const onlyW = resolveDrawBoardScale({ elements: els, form: { width_mm: "50", height_mm: "" } });
  assert.equal(onlyW.source, "form");
  assert.equal(onlyW.pxPerMm, 4);
  const rectOnlyW = boardSceneRect(board, onlyW.pxPerMm);
  assert.ok(Math.abs(onlyW.patternBounds.width / rectOnlyW.width - 50 / 100) < 1e-9);
  assert.ok(Math.abs(onlyW.patternBounds.height / rectOnlyW.height - 25 / 80) < 1e-9);

  // 只填高 = 40 mm -> 成品 80 × 40 mm；图案高 / 板子高 必须 = 40 / 80 = 0.5
  const onlyH = resolveDrawBoardScale({ elements: els, form: { width_mm: "", height_mm: "40" } });
  assert.equal(onlyH.pxPerMm, 2.5);
  const rectOnlyH = boardSceneRect(board, onlyH.pxPerMm);
  assert.ok(Math.abs(onlyH.patternBounds.height / rectOnlyH.height - 40 / 80) < 1e-9);
  assert.ok(Math.abs(onlyH.patternBounds.width / rectOnlyH.width - 80 / 100) < 1e-9);

  // 宽高都填 = 60 × 20 mm（高度更紧，等比锁为 40 × 20 mm）
  const both = resolveDrawBoardScale({ elements: els, form: { width_mm: "60", height_mm: "20" } });
  assert.equal(both.pxPerMm, 5);
  assert.equal(both.patternSizeMm.widthMm, 40);
  assert.equal(both.patternSizeMm.heightMm, 20);
  const rectBoth = boardSceneRect(board, both.pxPerMm);
  assert.ok(Math.abs(both.patternBounds.width / rectBoth.width - 40 / 100) < 1e-9);
  assert.ok(Math.abs(both.patternBounds.height / rectBoth.height - 20 / 80) < 1e-9);
});

test("比例换算：留空时手画图形、照片与导入 SVG 统一按画板原比例，超行程自动缩小", () => {
  // 200 × 100 单位手画框 -> 50 × 25 mm，比例恒为 4 单位/mm（板子不会突然缩小）
  const hand = resolveDrawBoardScale({
    elements: [rect("h1", 0, 0, 200, 100)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(hand.source, "canvas");
  assert.equal(hand.autoFitted, false);
  assert.equal(hand.pxPerMm, 4);
  assert.deepEqual(hand.patternSizeMm, { widthMm: 50, heightMm: 25 });

  // 200 × 100 单位照片同样按 0.25 mm/单位 -> 50 × 25 mm
  const smallPhoto = resolveDrawBoardScale({
    elements: [photoEl("p0", 0, 0, 200, 100)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(smallPhoto.autoFitted, false);
  assert.equal(smallPhoto.pxPerMm, 4);
  assert.deepEqual(smallPhoto.patternSizeMm, { widthMm: 50, heightMm: 25 });

  // 500 × 400 单位照片（125 × 100 mm）在 100 × 100 机器内自动缩小 -> 96 × 76.8 mm
  const bigPhoto = resolveDrawBoardScale({
    elements: [photoEl("p1", 0, 0, 500, 400)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(bigPhoto.autoFitted, true);
  assert.ok(Math.abs(bigPhoto.patternSizeMm.widthMm - 96) < 1e-6);
  assert.ok(Math.abs(bigPhoto.patternSizeMm.heightMm - 76.8) < 1e-6);
  assert.ok(Math.abs(bigPhoto.pxPerMm - 500 / 96) < 1e-9);

  // 50 × 25 mm 导入 SVG：1:1，4 单位/mm；自定义 canvas_mm_per_unit=0.125 仍沿用
  const smallSvg = resolveDrawBoardScale({
    elements: [svgEl("s1", 0, 0, 50, 25)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(smallSvg.source, "canvas");
  assert.equal(smallSvg.autoFitted, false);
  assert.equal(smallSvg.pxPerMm, 4);

  const customSvg = resolveDrawBoardScale({
    elements: [svgEl("s-custom", 0, 0, 50, 25, 0.125)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(customSvg.pxPerMm, 8);
  assert.deepEqual(customSvg.patternSizeMm, { widthMm: 50, heightMm: 25 });

  // 200 × 100 mm 导入 SVG（800 × 400 单位）在 100 × 100 机器内：每边留 2 mm -> 缩到 96 × 48 mm
  const bigSvg = resolveDrawBoardScale({
    elements: [svgEl("s2", 0, 0, 200, 100)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(bigSvg.autoFitted, true);
  assert.ok(Math.abs(bigSvg.patternSizeMm.widthMm - 96) < 1e-6);
  assert.ok(Math.abs(bigSvg.patternSizeMm.heightMm - 48) < 1e-6);
  const boardRect = boardSceneRect({ widthMm: 100, heightMm: 80, cx: 400, cy: 200, locked: false }, bigSvg.pxPerMm);
  assert.ok(Math.abs(bigSvg.patternBounds.width / boardRect.width - 96 / 100) < 1e-9);
  assert.ok(Math.abs(bigSvg.patternBounds.height / boardRect.height - 48 / 80) < 1e-9);
});

test("比例换算：带 canvas_mm_per_unit 的预览优先用真值（不受过扫描和描边影响），旧预览回退 actual_width_mm", () => {
  const hand = [rect("h1", 0, 0, 200, 100)];
  // 矢量填充带 3 mm 过扫描：预览总宽 56 mm，但后端排版比例仍为 0.25 mm/单位 -> 板子比例恒为 4 单位/mm，不缩放
  const fillWithOverscan = resolveDrawBoardScale({
    elements: hand,
    form: { width_mm: "", height_mm: "" },
    previewSize: { widthMm: 56, heightMm: 25, canvasMmPerUnit: 0.25, autoFitted: false },
  });
  assert.equal(fillWithOverscan.source, "preview");
  assert.equal(fillWithOverscan.pxPerMm, 4);
  assert.deepEqual(fillWithOverscan.patternSizeMm, { widthMm: 50, heightMm: 25 });

  // 光栅含描边留白：预览总宽 50.5 mm，但比例仍是 0.25 mm/单位 -> 板子不缩 1%
  const rasterStroke = resolveDrawBoardScale({
    elements: hand,
    form: { width_mm: "", height_mm: "" },
    previewSize: { widthMm: 50.5, heightMm: 25.5, canvasMmPerUnit: 0.25, autoFitted: false },
  });
  assert.equal(rasterStroke.pxPerMm, 4);

  // 旧算法生成的未过期预览（不含 canvas_mm_per_unit，92.8 × 52.8 mm）回退按 actual_width_mm 换算
  const legacyPreview = resolveDrawBoardScale({
    elements: hand,
    form: { width_mm: "", height_mm: "" },
    previewSize: { widthMm: 92.8, heightMm: 52.8, autoFitted: false },
  });
  assert.equal(legacyPreview.source, "preview");
  assert.ok(Math.abs(legacyPreview.pxPerMm - 200 / 92.8) < 1e-9);

  // 重新预览后带回新算法的 0.25 mm/单位，比例回到 4 单位/mm
  const freshPreview = resolveDrawBoardScale({
    elements: hand,
    form: { width_mm: "", height_mm: "" },
    previewSize: { widthMm: 50, heightMm: 25, canvasMmPerUnit: 0.25, autoFitted: false },
  });
  assert.equal(freshPreview.source, "preview");
  assert.equal(freshPreview.pxPerMm, 4);
});

test("屏幕坐标换算：平移和缩放后板子与图案的相对屏幕位置误差为 0", () => {
  const pattern = rect("r1", 120, 80, 200, 100);
  const scale = resolveDrawBoardScale({ elements: [pattern], form: { width_mm: "50", height_mm: "" } });
  const board = { widthMm: 100, heightMm: 80, cx: 220, cy: 130, locked: false };
  const bScene = boardSceneRect(board, scale.pxPerMm);

  for (const view of [
    { scrollX: 0, scrollY: 0, zoom: 1 },
    { scrollX: 185.5, scrollY: -72.25, zoom: 0.65 },
    { scrollX: -320, scrollY: 410, zoom: 2.3 },
  ]) {
    const bScreen = boardScreenRect(bScene, view);
    const patLeft = (pattern.x + view.scrollX) * view.zoom;
    const patTop = (pattern.y + view.scrollY) * view.zoom;
    const patW = pattern.width * view.zoom;
    const patH = pattern.height * view.zoom;
    // 图案在板子正中间：左距 = 右距，上距 = 下距，宽比严格等于 50/100
    assert.ok(Math.abs((patLeft - bScreen.left) - (bScreen.left + bScreen.width - (patLeft + patW))) < 1e-9);
    assert.ok(Math.abs((patTop - bScreen.top) - (bScreen.top + bScreen.height - (patTop + patH))) < 1e-9);
    assert.ok(Math.abs(patW / bScreen.width - 0.5) < 1e-9);
  }
});

test("越界判断：考虑旋转、多选图形，忽略临时/持久参考底图", () => {
  const pxPerMm = 4;
  // 100 × 80 mm -> 400 × 320 场景单位，中心 (200, 160) -> [0, 0] ~ [400, 320]
  const sceneRect = boardSceneRect({ widthMm: 100, heightMm: 80, cx: 200, cy: 160, locked: false }, pxPerMm);

  // 未旋转 280 × 280 放得进 400 × 320
  const unrotated = resolveDrawBoardScale({
    elements: [rect("sq", 60, 20, 280, 280)],
    previewSize: { widthMm: 70, heightMm: 70 },
  });
  assert.equal(isPatternOutsideBoard(unrotated.patternBounds, sceneRect, pxPerMm), false);

  // 旋转 45° 后对角线 ≈ 396 > 320 -> 顶底角越界！
  const rotated = resolveDrawBoardScale({
    elements: [rect("sq", 60, 20, 280, 280, { angle: Math.PI / 4 })],
    previewSize: { widthMm: 70, heightMm: 70 },
  });
  assert.equal(isPatternOutsideBoard(rotated.patternBounds, sceneRect, pxPerMm), true);

  // 多个图形中只要有一个伸出去就提醒
  const multi = resolveDrawBoardScale({
    elements: [rect("a", 50, 50, 80, 80), rect("b", 350, 50, 80, 80)],
    previewSize: { widthMm: 95, heightMm: 20 },
  });
  assert.equal(isPatternOutsideBoard(multi.patternBounds, sceneRect, pxPerMm), true);

  // 超大的临时参考底图和持久参考底图不触发越界
  const withRefs = resolveDrawBoardScale({
    elements: [
      rect("in", 100, 100, 100, 80),
      refEl("temp-ref", -1000, -1000, 3000, 2000, true),
      refEl("saved-ref", -500, -500, 2000, 1500, false),
    ],
    previewSize: { widthMm: 25, heightMm: 20 },
  });
  assert.equal(isPatternOutsideBoard(withRefs.patternBounds, sceneRect, pxPerMm), false);
  assert.equal(BOARD_OVERFLOW_MESSAGE, "图案有一部分在板子外面");

  // 多图层仅归层元素参与判断
  const layeredEls = selectBoardPatternElements(
    [rect("in", 100, 100, 80, 80), rect("unassigned-out", 900, 900, 80, 80)],
    { hasAssignedLayers: true, assignedElements: [rect("in", 100, 100, 80, 80)] },
  );
  assert.deepEqual(layeredEls.map((e) => e.id), ["in"]);
});

test("尺寸校验、本机存取与损坏回退", () => {
  assert.equal(validateBoardDimensionMm("").empty, true);
  assert.equal(validateBoardDimensionMm("0").valid, false);
  assert.equal(validateBoardDimensionMm("-12").valid, false);
  assert.equal(validateBoardDimensionMm("abc").valid, false);
  assert.equal(validateBoardDimensionMm(String(MAX_BOARD_MM + 1)).valid, false);
  assert.deepEqual(validateBoardDimensionMm("125.56"), { valid: true, empty: false, value: 125.6, error: "" });
  assert.equal(formatBoardMm(100), "100");
  assert.equal(formatBoardMm(80.5), "80.5");

  const storage = memoryStorage();
  const sample = { widthMm: 140, heightMm: 95, cx: 260.25, cy: 180.5, locked: true };
  assert.equal(writeDrawBoard(storage, sample), true);
  const loaded = readDrawBoard(storage);
  assert.equal(loaded.saved, true);
  assert.deepEqual(loaded, { ...sample, saved: true });

  // 各种损坏内容均回退默认值
  const brokenSamples = [
    "",
    "{not json",
    "[]",
    JSON.stringify({ version: 2, widthMm: 100, heightMm: 80, cx: 0, cy: 0, locked: false }),
    JSON.stringify({ version: 1, widthMm: 0, heightMm: 80, cx: 0, cy: 0, locked: false }),
    JSON.stringify({ version: 1, widthMm: 100, heightMm: 99999, cx: 0, cy: 0, locked: false }),
    JSON.stringify({ version: 1, widthMm: 100, heightMm: 80, cx: 10, cy: null, locked: false }),
    JSON.stringify({ version: 1, widthMm: 100, heightMm: 80, cx: "10", cy: 20, locked: false }),
    JSON.stringify({ version: 1, widthMm: 100, heightMm: 80, cx: 10, cy: 20, locked: "true" }),
  ];
  for (const raw of brokenSamples) {
    assert.equal(parseDrawBoard(raw), null, `应拒绝损坏值: ${raw}`);
    const st = memoryStorage({ [DRAW_BOARD_KEY]: raw });
    assert.deepEqual(readDrawBoard(st), { ...defaultDrawBoard(), saved: false });
  }

  // 存储抛错时也不崩
  const throwingStorage = { getItem() { throw new Error("quota"); }, setItem() { throw new Error("quota"); } };
  assert.deepEqual(readDrawBoard(throwingStorage), { ...defaultDrawBoard(), saved: false });
  assert.equal(writeDrawBoard(throwingStorage, sample), false);
  assert.equal(serializeDrawBoard({ widthMm: -1, heightMm: 80 }), "");
});

test("初始居中、拖角改大小、方向键微调与锁定拦截", () => {
  // 有图案时对齐图案中心；空画布对齐视口中心
  assert.deepEqual(
    computeInitialBoardCenter({ patternBounds: { x: 100, y: 200, width: 300, height: 100 } }),
    { cx: 250, cy: 250 },
  );
  assert.deepEqual(
    computeInitialBoardCenter({ patternBounds: null, appState: { width: 1000, height: 600, scrollX: 50, scrollY: -20, zoom: { value: 2 } } }),
    { cx: 200, cy: 170 },
  );

  // 拖右下角改大小：左上角不动，下限 MIN_DRAG_BOARD_MM
  const resized = resizeBoardFromCorner({
    startWidthMm: 100,
    startHeightMm: 80,
    startLeftScene: 50,
    startTopScene: 40,
    dxScene: 80,
    dyScene: -40,
    pxPerMm: 4,
  });
  assert.equal(resized.widthMm, 120);
  assert.equal(resized.heightMm, 70);
  assert.equal(resized.cx - (resized.widthMm * 4) / 2, 50);
  assert.equal(resized.cy - (resized.heightMm * 4) / 2, 40);

  const clamped = resizeBoardFromCorner({
    startWidthMm: 20,
    startHeightMm: 20,
    startLeftScene: 0,
    startTopScene: 0,
    dxScene: -400,
    dyScene: -400,
    pxPerMm: 4,
  });
  assert.equal(clamped.widthMm, MIN_DRAG_BOARD_MM);
  assert.equal(clamped.heightMm, MIN_DRAG_BOARD_MM);

  // 方向键微调：未锁可动，锁住后不动
  const unlocked = { widthMm: 100, heightMm: 80, cx: 200, cy: 160, locked: false };
  const moved = nudgeBoardPosition(unlocked, 5, -2, 4);
  assert.equal(moved.cx, 220);
  assert.equal(moved.cy, 152);
  const grown = nudgeBoardSize(unlocked, 10, 5, 4);
  assert.equal(grown.widthMm, 110);
  assert.equal(grown.heightMm, 85);
  assert.equal(grown.cx - (grown.widthMm * 4) / 2, 0);
  assert.equal(grown.cy - (grown.heightMm * 4) / 2, 0);

  const locked = { ...unlocked, locked: true };
  assert.equal(nudgeBoardPosition(locked, 5, 5, 4), locked);
  assert.equal(nudgeBoardSize(locked, 5, 5, 4), locked);
});

test("让图案回到画面中间：同时放进图案与板子；空画布只放进板子", () => {
  const boardRect = { x: 0, y: 0, width: 400, height: 320 };
  const elementBounds = { x: 600, y: 100, width: 200, height: 100 };

  const both = computeFitViewport({ elementBounds, boardRect, viewportWidth: 1200, viewportHeight: 800 });
  assert.ok(both && both.zoom > 0);
  // 板子左沿和图案右沿都落在视口内
  const leftScreen = (boardRect.x + both.scrollX) * both.zoom;
  const rightScreen = (elementBounds.x + elementBounds.width + both.scrollX) * both.zoom;
  assert.ok(leftScreen >= 0 && rightScreen <= 1200, `左右边界应落在画面内: ${leftScreen} ~ ${rightScreen}`);

  // 空画布 fitDrawContent 把板子放进画面，不触碰元素
  let updated = null;
  const api = {
    getAppState: () => ({ width: 1000, height: 700, scrollX: -5000, scrollY: -5000, zoom: { value: 0.2 } }),
    getSceneElements: () => [],
    updateScene: (patch) => { updated = patch; },
  };
  assert.equal(fitDrawContent(api, null, boardRect), true);
  assert.ok(updated?.appState?.zoom?.value > 0);
  assert.equal("elements" in updated, false);
  const bScreen = boardScreenRect(boardRect, {
    scrollX: updated.appState.scrollX,
    scrollY: updated.appState.scrollY,
    zoom: updated.appState.zoom.value,
  });
  assert.ok(bScreen.left >= 0 && bScreen.left + bScreen.width <= 1000);
  assert.ok(bScreen.top >= 0 && bScreen.top + bScreen.height <= 700);
  assert.equal(DEFAULT_BOARD_WIDTH_MM, 100);
  assert.equal(DEFAULT_BOARD_HEIGHT_MM, 80);
});

test("标签条自动夹进安全区：平时在板子左上外沿，靠近顶栏/底栏/边缘时夹住，板子完全出画才隐藏", () => {
  const base = { stageWidth: 390, stageHeight: 460, barWidth: 180, barHeight: 44, safeTop: 100, safeBottom: 400 };
  // 平时在板子左上外沿
  assert.deepEqual(
    computeBoardBarLayout({ ...base, boardScreen: { left: 60, top: 180, width: 240, height: 192 } }),
    { visible: true, left: 60, top: 130 },
  );
  // 板子靠近顶部工具条/状态条：夹在 safeTop 下方，不被盖住
  assert.deepEqual(
    computeBoardBarLayout({ ...base, boardScreen: { left: 60, top: 30, width: 240, height: 192 } }),
    { visible: true, left: 60, top: 100 },
  );
  // 板子偏左/偏右/偏下：分别夹到 padX、右沿与 safeBottom
  assert.deepEqual(
    computeBoardBarLayout({ ...base, boardScreen: { left: -50, top: 430, width: 240, height: 192 } }),
    { visible: true, left: 8, top: 356 },
  );
  assert.deepEqual(
    computeBoardBarLayout({ ...base, boardScreen: { left: 310, top: 200, width: 240, height: 192 } }),
    { visible: true, left: 202, top: 150 },
  );
  // 矮横屏上方放不下但左右宽裕时，优先顺延贴在板子右侧外沿（右侧放不下再贴左侧），不盖住板子中央
  assert.deepEqual(
    computeBoardBarLayout({
      stageWidth: 820, stageHeight: 220, barWidth: 190, barHeight: 48, safeTop: 58, safeBottom: 162,
      boardScreen: { left: 340, top: 64, width: 140, height: 112 },
    }),
    { visible: true, left: 486, top: 64 },
  );
  assert.deepEqual(
    computeBoardBarLayout({
      stageWidth: 820, stageHeight: 220, barWidth: 190, barHeight: 48, safeTop: 58, safeBottom: 162,
      boardScreen: { left: 600, top: 64, width: 140, height: 112 },
    }),
    { visible: true, left: 404, top: 64 },
  );
  // 板子完全离开画面时隐藏
  for (const off of [
    { left: -250, top: 150, width: 240, height: 192 },
    { left: 395, top: 150, width: 240, height: 192 },
    { left: 60, top: -200, width: 240, height: 192 },
    { left: 60, top: 465, width: 240, height: 192 },
  ]) {
    assert.equal(computeBoardBarLayout({ ...base, boardScreen: off }).visible, false);
  }
});
