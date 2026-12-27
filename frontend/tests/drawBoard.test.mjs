import test from "node:test";
import assert from "node:assert/strict";
import {
  BOARD_OVERFLOW_MESSAGE,
  BOARD_UNCERTAIN_NOTE,
  DEFAULT_BOARD_HEIGHT_MM,
  DEFAULT_BOARD_WIDTH_MM,
  DRAW_BOARD_KEY,
  MAX_BOARD_MM,
  MIN_DRAG_BOARD_MM,
  boardSceneRect,
  boardScreenRect,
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
  assert.equal(empty.uncertain, false);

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
  assert.equal(onlyW.uncertain, false);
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

test("比例换算：导入 SVG 留空按 1:1，超出机器行程自动缩小后比例仍然准确", () => {
  // 50 × 25 mm SVG 在 100 × 100 机器内：1:1，4 单位/mm
  const smallSvg = resolveDrawBoardScale({
    elements: [svgEl("s1", 0, 0, 50, 25)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(smallSvg.source, "imported_vector");
  assert.equal(smallSvg.autoFitted, false);
  assert.equal(smallSvg.uncertain, false);
  assert.equal(smallSvg.pxPerMm, 4);

  // 200 × 100 mm SVG（800 × 400 单位）在 100 × 100 机器内：每边留 2 mm -> 缩到 96 × 48 mm
  const bigSvg = resolveDrawBoardScale({
    elements: [svgEl("s2", 0, 0, 200, 100)],
    form: { width_mm: "", height_mm: "" },
    maxWidthMm: 100,
    maxHeightMm: 100,
  });
  assert.equal(bigSvg.autoFitted, true);
  assert.equal(bigSvg.uncertain, false);
  assert.ok(Math.abs(bigSvg.patternSizeMm.widthMm - 96) < 1e-6);
  assert.ok(Math.abs(bigSvg.patternSizeMm.heightMm - 48) < 1e-6);
  const boardRect = boardSceneRect({ widthMm: 100, heightMm: 80, cx: 400, cy: 200, locked: false }, bigSvg.pxPerMm);
  assert.ok(Math.abs(bigSvg.patternBounds.width / boardRect.width - 96 / 100) < 1e-9);
  assert.ok(Math.abs(bigSvg.patternBounds.height / boardRect.height - 48 / 80) < 1e-9);
});

test("比例换算：手画图形和照片在留空且无预览时提示“大小以预览为准”，拿到预览后精确对齐", () => {
  const hand = [rect("h1", 0, 0, 200, 100)];
  const photo = [photoEl("p1", 0, 0, 500, 400)];

  const handEst = resolveDrawBoardScale({ elements: hand, form: { width_mm: "", height_mm: "" }, maxWidthMm: 100, maxHeightMm: 100 });
  assert.equal(handEst.source, "estimated");
  assert.equal(handEst.uncertain, true);
  assert.equal(handEst.note, BOARD_UNCERTAIN_NOTE);
  assert.ok(handEst.pxPerMm > 0);

  // 大照片在 100 × 100 机器内自动缩小估计
  const photoEst = resolveDrawBoardScale({ elements: photo, form: { width_mm: "", height_mm: "" }, maxWidthMm: 100, maxHeightMm: 100 });
  assert.equal(photoEst.autoFitted, true);
  assert.equal(photoEst.uncertain, true);
  assert.equal(photoEst.note, BOARD_UNCERTAIN_NOTE);

  // 新鲜预览返回后取消不确定标记，按实际预览尺寸换算
  const withPreview = resolveDrawBoardScale({
    elements: photo,
    form: { width_mm: "", height_mm: "" },
    previewSize: { widthMm: 80, heightMm: 64, autoFitted: true },
  });
  assert.equal(withPreview.source, "preview");
  assert.equal(withPreview.uncertain, false);
  assert.equal(withPreview.note, "");
  assert.ok(Math.abs(withPreview.pxPerMm - 500 / 80) < 1e-9);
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
