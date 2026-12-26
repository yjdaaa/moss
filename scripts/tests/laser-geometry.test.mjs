// 激光图形几何比对纯函数与变异验证单测：
// - 验证独立 G-code 解析器（G0/G1/G2/G3、G90/G91、G20/G21、G92、M3/M4/M5、S 模态、不认识运动指令报错）；
// - 先证真能抓错：对正确刀路人为施加 8 类必测变异（镜像、放大 3%、平移 1 mm、删一个图形、把孔填掉、
//   多刻一条线、白色遮挡失效、上下颠倒）+ 重复刻 + 空刀路，每一种必须判不通过，原样必须通过；
// - 验证三联分色差异图 PNG 输出合法。

import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { GcodeParseError, parseGcodeGeometry } from "../laser-bench/gcode-geometry.mjs";
import {
  BUILTIN_GEOMETRY_CASES,
  buildAnalyticDrawOracle,
  buildAsymmetricTestImage,
  extractStandaloneSfntFace,
  findFontForGeometryTest,
} from "../laser-bench/geometry-cases.mjs";
import {
  compareGeometry,
  detectDuplicateBurns,
  exactEuclideanDistanceTransform,
  renderDiffPng,
} from "../laser-bench/geometry-compare.mjs";

import {
  applyRealGcodeDestructiveMutation,
  detectPlaywrightBrowser,
  extractSkippedSvgItems,
  inspectHostBinaryFreshness,
  isExpectedHorizontallySymmetric,
  parseGeometryCliArgs,
} from "../laser-bench/laser-geometry-bench.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

// ---------- 辅助：从物理折线/扫描线直接生成标准测试 G-code ----------

function gcodeFromPolylines(polylines, { power = 400, feed = 1800, g92 = [0, 0] } = {}) {
  const lines = [
    "; test gcode",
    "G21",
    "G90",
    "G94",
    "G17",
    `G92 X${g92[0].toFixed(3)} Y${g92[1].toFixed(3)} Z0`,
    "M4 S0",
    "G0 F3000",
  ];
  let needFeed = true;
  for (const poly of polylines) {
    if (poly.length < 2) continue;
    lines.push(`G0 X${poly[0][0].toFixed(3)} Y${poly[0][1].toFixed(3)} S0`);
    for (let i = 1; i < poly.length; i += 1) {
      const fPart = needFeed ? ` F${feed}` : "";
      needFeed = false;
      lines.push(`G1 X${poly[i][0].toFixed(3)} Y${poly[i][1].toFixed(3)} S${power}${fPart}`);
    }
  }
  lines.push("S0", "M5", "M2");
  return `${lines.join("\n")}\n`;
}

/** 对 G-code 中的 X/Y 坐标执行几何变异（用于证明比对引擎能抓到各类变形/偏移/翻转）。 */
function mutateGcodeCoords(gcode, transformPoint) {
  return gcode
    .split(/\r?\n/)
    .map((line) => {
      const trimmed = line.trim();
      if (!/^(G0|G1)\b/i.test(trimmed)) return line;
      const xm = /\bX([+-]?\d+(?:\.\d+)?)/i.exec(trimmed);
      const ym = /\bY([+-]?\d+(?:\.\d+)?)/i.exec(trimmed);
      if (!xm || !ym) return line;
      const [nx, ny] = transformPoint(Number(xm[1]), Number(ym[1]));
      return line
        .replace(/\bX[+-]?\d+(?:\.\d+)?/i, `X${nx.toFixed(3)}`)
        .replace(/\bY[+-]?\d+(?:\.\d+)?/i, `Y${ny.toFixed(3)}`);
    })
    .join("\n");
}

function makeAsymmetricOutlineFixture() {
  // 不对称组合图形（左：非对称 F 形轮廓 + 右上：小矩形，无任何镜像/旋转对称性）
  const fPoly = [
    [0, 0], [4, 0], [4, 8], [10, 8], [10, 12], [4, 12], [4, 16], [12, 16], [12, 20], [0, 20], [0, 0],
  ];
  const smallBox = [
    [16, 12], [24, 12], [24, 20], [16, 20], [16, 12],
  ];
  return {
    polylines: [fPoly, smallBox],
    bounds: { minX: 0, minY: 0, maxX: 24, maxY: 20, width: 24, height: 20 },
  };
}

function makeHoledFillFixture() {
  // 外框 24×20 实心矩形，内部挖掉一个 8×8 矩形孔（[8,16]×[6,14]）+ 右侧被白色条遮挡（[20,24]×[0,10]）
  const outer = [[0, 0], [24, 0], [24, 20], [0, 20], [0, 0]];
  const hole = [[8, 6], [16, 6], [16, 14], [8, 14], [8, 6]];
  const whiteCut = [[19, 0], [24, 0], [24, 10], [19, 10], [19, 0]];

  // 独立生成正确扫描填充线（间距 0.1 mm）
  const spacing = 0.1;
  const scanPolys = [];
  for (let y = 0.05; y < 20; y += spacing) {
    // 求出该 y 处的有效实心区间：[0,24] 减去孔 [8,16]（当 6<=y<=14）和白遮挡 [19,24]（当 0<=y<=10）
    let intervals = [[0, 24]];
    const subtract = (segs, a, b) => {
      const next = [];
      for (const [s, e] of segs) {
        if (b <= s || a >= e) {
          next.push([s, e]);
        } else {
          if (a > s) next.push([s, a]);
          if (b < e) next.push([b, e]);
        }
      }
      return next;
    };
    if (y >= 6 && y <= 14) intervals = subtract(intervals, 8, 16);
    if (y >= 0 && y <= 10) intervals = subtract(intervals, 19, 24);
    for (const [x1, x2] of intervals) {
      if (x2 - x1 > 0.01) scanPolys.push([[x1, y], [x2, y]]);
    }
  }

  return {
    expected: {
      kind: "fill",
      bounds: { minX: 0, minY: 0, maxX: 24, maxY: 20, width: 24, height: 20 },
      paintOps: [
        { type: "fill", rings: [outer] },
        { type: "erase", rings: [hole] },
        { type: "erase", rings: [whiteCut] },
      ],
      whiteOcclusionRings: [whiteCut],
    },
    scanPolys,
    spacing,
  };
}

// ---------- 1. 独立 G-code 解析器测试 ----------

test("G-code 解析器：G0/G1、M3/M4/M5、S 模态与 G90/G91/G20/G21/G92 准确解析", () => {
  const gcode = [
    "; 注释行",
    "(括号注释) G21 G90 G17",
    "G92 X5 Y5 Z0",
    "M4 S500",
    "G0 X5 Y5", // 起点不移动
    "G0 X15 Y5", // G0 快速移动：即使 M4 S500 也绝不出光
    "G1 X25 Y5 F1200", // 出光：head (10,0) -> (20,0)，长度 10 mm
    "G1 X25 Y15 S0", // S0 关光滑行：不出光
    "M5",
    "G1 X15 Y15 S500", // M5 关闭态：即使写 S500 也不出光
    "M3 S400",
    "G91",
    "G1 X-10 Y0", // 相对坐标出光：head (10,10) -> (0,10)，长度 10 mm
    "G20", // 切英寸（1 in = 25.4 mm）
    "G1 X0 Y1", // 相对 +25.4 mm 出光
    "G21 G90 M5",
    "M2",
  ].join("\n");

  const parsed = parseGcodeGeometry(gcode);
  assert.equal(parsed.segments.length, 3, "只统计真正出光的 3 段移动");
  assert.ok(Math.abs(parsed.segments[0].x1 - 10) < 1e-6 && Math.abs(parsed.segments[0].x2 - 20) < 1e-6);
  assert.ok(Math.abs(parsed.segments[1].x1 - 10) < 1e-6 && Math.abs(parsed.segments[1].x2 - 0) < 1e-6);
  assert.ok(Math.abs(parsed.segments[2].lengthMm - 25.4) < 1e-5, "G20 英寸换算为 25.4 mm");
  assert.ok(Math.abs(parsed.stats.totalBurnLengthMm - 45.4) < 1e-4);
  assert.deepEqual(parsed.initialG92, { x: 5, y: 5, z: 0 });
  assert.equal(parsed.stats.programEnded, true);
});

test("G-code 解析器：G2/G3 圆弧（I/J 整圆与 R 半圆）正确离散", () => {
  // 半径 10 mm 的整圆（圆心 (10, 10)，起点 (0, 10)，I=10, J=0）
  const fullCircle = [
    "G21 G90 G17",
    "M4 S300",
    "G0 X0 Y10",
    "G2 X0 Y10 I10 J0 F1000",
    "M5",
  ].join("\n");
  const c = parseGcodeGeometry(fullCircle);
  assert.equal(c.stats.hasArcs, true);
  assert.ok(Math.abs(c.stats.totalBurnLengthMm - 2 * Math.PI * 10) < 0.15, `整圆周长应约 62.83 mm，实际 ${c.stats.totalBurnLengthMm}`);
  assert.ok(Math.abs(c.bounds.width - 20) < 0.05 && Math.abs(c.bounds.height - 20) < 0.05);

  // R 格式逆时针半圆：(0,0) -> (20,0)，R=10，逆时针下半圆经过 (10, -10)
  const semiArc = [
    "G21 G90 G17",
    "M4 S300",
    "G0 X0 Y0",
    "G3 X20 Y0 R10 F1000",
    "M5",
  ].join("\n");
  const s = parseGcodeGeometry(semiArc);
  assert.ok(Math.abs(s.stats.totalBurnLengthMm - Math.PI * 10) < 0.1);
  assert.ok(Math.abs(s.bounds.minY - (-10)) < 0.05 && Math.abs(s.bounds.maxY - 0) < 0.05);
});

test("G-code 解析器：遇到不认识的运动指令或非法语法立即报错，绝不跳过", () => {
  for (const bad of [
    "G21\nG28 X0 Y0\n",
    "G21\nG53 G0 X0 Y0\n",
    "G21\nG18\nG2 X10 Y0 I5 J0\n",
    "G21\nG81 X10 Y10\n",
    "G21\nG1 X10 Y10 A5\n",
    "G21\nM4 S-10\n",
    "G21\nM4 S300\nG2 X10 Y0\n", // 缺 I/J/R
    "G21\nG1 X10 (未闭合注释\n",
    "$H\n",
  ]) {
    assert.throws(() => parseGcodeGeometry(bad), GcodeParseError, `非法 G-code 必须抛错: ${bad}`);
  }
});

test("精确 2D 欧氏距离变换验证", () => {
  const mask = new Uint8Array(5 * 5);
  mask[2 * 5 + 2] = 1; // 中心 (2,2)
  const dist = exactEuclideanDistanceTransform(mask, 5, 5);
  assert.equal(dist[2 * 5 + 2], 0);
  assert.ok(Math.abs(dist[0] - Math.hypot(2, 2)) < 1e-5);
  assert.ok(Math.abs(dist[2 * 5 + 4] - 2) < 1e-5);
});

// ---------- 2. 变异验证：原样通过，8 类必测变异 + 重复刻 + 空刀路全部必判不通过 ----------

test("变异验证（轮廓类）：原样通过；镜像 / 上下颠倒 / 放大 3% / 平移 1 mm / 删图形 / 多刻一线 / 重复刻 全部判不通过", () => {
  const fixture = makeAsymmetricOutlineFixture();
  const expected = { kind: "outline", polylines: fixture.polylines, bounds: fixture.bounds };
  const cleanGcode = gcodeFromPolylines(fixture.polylines);

  // 0. 原样必须通过
  const okRes = compareGeometry({ expected, actualParsed: parseGcodeGeometry(cleanGcode), sourceKind: "draw" });
  assert.equal(okRes.passed, true, `原样正确刀路必须通过，实际失败：${okRes.failures.join("; ")}`);
  assert.ok(okRes.metrics.contour.hausdorffMm <= 0.08);
  assert.equal(okRes.metrics.components.missing, 0);
  assert.equal(okRes.metrics.components.extra, 0);
  assert.equal(okRes.metrics.duplicateBurn.lengthMm, 0);

  // 1. 左右镜像（x -> 24 - x）
  const mirrored = mutateGcodeCoords(cleanGcode, (x, y) => [24 - x, y]);
  const rMirror = compareGeometry({ expected, actualParsed: parseGcodeGeometry(mirrored), sourceKind: "draw" });
  assert.equal(rMirror.passed, false, "左右镜像必须判不通过");
  assert.equal(rMirror.metrics.orientation.suspectedTransform, "mirror_x", "应准确诊断左右镜像");

  // 2. 上下颠倒（y -> 20 - y）
  const flipped = mutateGcodeCoords(cleanGcode, (x, y) => [x, 20 - y]);
  const rFlip = compareGeometry({ expected, actualParsed: parseGcodeGeometry(flipped), sourceKind: "draw" });
  assert.equal(rFlip.passed, false, "上下颠倒必须判不通过");
  assert.equal(rFlip.metrics.orientation.suspectedTransform, "mirror_y", "应准确诊断上下颠倒");

  // 3. 放大 3%（绕中心缩放 1.03×）
  const scaled3 = mutateGcodeCoords(cleanGcode, (x, y) => [12 + (x - 12) * 1.03, 10 + (y - 10) * 1.03]);
  const rScale = compareGeometry({ expected, actualParsed: parseGcodeGeometry(scaled3), sourceKind: "draw" });
  assert.equal(rScale.passed, false, "放大 3% 必须判不通过");
  assert.ok(rScale.failures.some((f) => /宽度偏差|高度偏差|轮廓/.test(f)));

  // 4. 平移 1 mm（x + 1.0）
  const shifted1 = mutateGcodeCoords(cleanGcode, (x, y) => [x + 1.0, y]);
  const rShift = compareGeometry({ expected, actualParsed: parseGcodeGeometry(shifted1), sourceKind: "draw" });
  assert.equal(rShift.passed, false, "平移 1 mm 必须判不通过");
  assert.ok(rShift.failures.some((f) => /位置偏移/.test(f)));

  // 5. 删一个图形（只保留 F，删掉右上角小矩形）
  const deletedShape = gcodeFromPolylines([fixture.polylines[0]]);
  const rDel = compareGeometry({ expected, actualParsed: parseGcodeGeometry(deletedShape), sourceKind: "draw" });
  assert.equal(rDel.passed, false, "删一个图形必须判不通过");
  assert.ok(rDel.metrics.components.missing >= 1, "应检出漏刻连通图形");

  // 6. 多刻一条线（在右下空白处多刻一条 8 mm 斜线）
  const extraLine = gcodeFromPolylines([...fixture.polylines, [[15, 2], [23, 6]]]);
  const rExtra = compareGeometry({ expected, actualParsed: parseGcodeGeometry(extraLine), sourceKind: "draw" });
  assert.equal(rExtra.passed, false, "多刻一条线必须判不通过");
  assert.ok(rExtra.metrics.contour.maxExtraDistMm > 2.0);
  assert.ok(rExtra.metrics.components.extra >= 1);

  // 7. 重复刻（把右上角小矩形再刻一遍）
  const dupGcode = gcodeFromPolylines([...fixture.polylines, fixture.polylines[1]]);
  const rDup = compareGeometry({ expected, actualParsed: parseGcodeGeometry(dupGcode), sourceKind: "draw" });
  assert.equal(rDup.passed, false, "重复刻必须判不通过");
  assert.ok(rDup.metrics.duplicateBurn.lengthMm > 20, `重复长度应接近小矩形周长 32 mm，实际 ${rDup.metrics.duplicateBurn.lengthMm}`);

  // 8. 空刀路（全程 S0 不出光）
  const emptyBurn = gcodeFromPolylines(fixture.polylines, { power: 0 });
  const rEmpty = compareGeometry({ expected, actualParsed: parseGcodeGeometry(emptyBurn), sourceKind: "draw" });
  assert.equal(rEmpty.passed, false, "空刀路必须判不通过");
});

test("变异验证（填充+孔洞+白色遮挡）：原样通过；把孔填掉 / 白色遮挡失效 / 放大 3% / 平移 1 mm / 多刻一线 全部判不通过", () => {
  const { expected, scanPolys, spacing } = makeHoledFillFixture();
  const cleanGcode = gcodeFromPolylines(scanPolys);

  // 0. 原样必须通过
  const okRes = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(cleanGcode),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(okRes.passed, true, `原样带孔+白遮挡填充必须通过，实际失败：${okRes.failures.join("; ")}`);
  assert.equal(okRes.metrics.holes.length, 1, "应自动识别 1 个封闭孔洞");
  assert.equal(okRes.metrics.holes[0].ok, true);
  assert.equal(okRes.metrics.whiteOcclusion.ok, true);

  // 1. 把孔填掉（在孔区域 [8,16]×[6,14] 也铺满扫描线）
  const holeFillPolys = [];
  for (let y = 6.05; y < 14; y += spacing) holeFillPolys.push([[8, y], [16, y]]);
  const holeFilledGcode = gcodeFromPolylines([...scanPolys, ...holeFillPolys]);
  const rHole = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(holeFilledGcode),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rHole.passed, false, "把孔填掉必须判不通过");
  assert.equal(rHole.metrics.holes[0].ok, false, "孔洞留白检查必须判失败");
  assert.ok(rHole.metrics.holes[0].burnedRatio > 0.8);

  // 2. 白色遮挡失效（在右下白色遮挡区 [19,24]×[0,10] 照样出光）
  const whiteBrokenPolys = [];
  for (let y = 0.05; y < 10; y += spacing) whiteBrokenPolys.push([[19, y], [24, y]]);
  const whiteBrokenGcode = gcodeFromPolylines([...scanPolys, ...whiteBrokenPolys]);
  const rWhite = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(whiteBrokenGcode),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rWhite.passed, false, "白色遮挡失效必须判不通过");
  assert.equal(rWhite.metrics.whiteOcclusion.ok, false, "白色遮挡留白检查必须判失败");
  assert.ok(rWhite.metrics.fill.extraAreaMm2 > 30);

  // 3. 填充多刻一条线（在孔洞中央划一刀）
  const strayLineGcode = gcodeFromPolylines([...scanPolys, [[9, 10], [15, 10]]]);
  const rStray = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(strayLineGcode),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rStray.passed, false, "孔内多刻一条线必须判不通过");
  assert.ok(rStray.metrics.fill.maxExtraDistMm > 2.0);

  // 4. 填充放大 3%
  const scaledFill = mutateGcodeCoords(cleanGcode, (x, y) => [12 + (x - 12) * 1.03, 10 + (y - 10) * 1.03]);
  const rScale = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(scaledFill),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rScale.passed, false, "填充放大 3% 必须判不通过");

  // 5. 填充平移 1 mm
  const shiftedFill = mutateGcodeCoords(cleanGcode, (x, y) => [x, y + 1.0]);
  const rShift = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(shiftedFill),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rShift.passed, false, "填充平移 1 mm 必须判不通过");

  // 5b. 填充内部重复刻（模拟重叠区域被扫描两遍）
  const dupInteriorScans = [];
  for (let y = 1.05; y < 5.0; y += spacing) dupInteriorScans.push([[1, y], [18, y]]);
  const dupFillGcode = gcodeFromPolylines([...scanPolys, ...dupInteriorScans]);
  const rDupFill = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(dupFillGcode),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rDupFill.passed, false, "填充内部重复扫描必须判不通过");
  assert.ok(rDupFill.metrics.duplicateBurn.lengthMm > 50, `应检出内部重复扫长度 > 50 mm，实际 ${rDupFill.metrics.duplicateBurn.lengthMm}`);

  // 5c. M1：填充内部垂直/斜向/水平非扫描描边（方向不限，模拟重叠矩形残留内部描边）必须全部判不通过
  const verticalInnerStroke = gcodeFromPolylines([...scanPolys, [[4, 2], [4, 18]]]);
  const rVertStroke = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(verticalInnerStroke),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rVertStroke.passed, false, "填充内部垂直描边必须判不通过");
  assert.ok(rVertStroke.metrics.duplicateBurn.interiorStrokeLengthMm > 14, `内部垂直描边长度应 > 14 mm，实际 ${rVertStroke.metrics.duplicateBurn.interiorStrokeLengthMm}`);

  const diagInnerStroke = gcodeFromPolylines([...scanPolys, [[1, 1], [6, 18]]]);
  const rDiagStroke = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(diagInnerStroke),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rDiagStroke.passed, false, "填充内部斜向描边必须判不通过");
  assert.ok(rDiagStroke.metrics.duplicateBurn.interiorStrokeLengthMm > 14);

  const innerBoxStroke = gcodeFromPolylines([...scanPolys, [[1, 1], [6, 1], [6, 5], [1, 5], [1, 1]]]);
  const rBoxStroke = compareGeometry({
    expected,
    actualParsed: parseGcodeGeometry(innerBoxStroke),
    sourceKind: "draw",
    lineSpacingMm: spacing,
  });
  assert.equal(rBoxStroke.passed, false, "填充内部完整矩形描边（含水平边）必须判不通过");
  assert.ok(rBoxStroke.metrics.duplicateBurn.interiorStrokeLengthMm > 16);

  // 5d. 贴着填充外边多描一圈：面积看不出来，按“哪些边该描”单独报；该描的边描了则不报
  const outerBox = [[0, 0], [24, 0], [24, 20], [0, 20], [0, 0]];
  const withOuterStroke = parseGcodeGeometry(gcodeFromPolylines([...scanPolys, outerBox]));
  const strokeCheck = (strokePolylines) =>
    compareGeometry({ expected: { ...expected, strokePolylines }, actualParsed: withOuterStroke, sourceKind: "draw", lineSpacingMm: spacing })
      .failures.filter((line) => line.includes("多余描边"));
  assert.equal(strokeCheck([]).length, 1, "没要描边的填充被描了外框，必须报出来");
  assert.deepEqual(strokeCheck([outerBox]), []);

  // 6. 差异图 PNG 编码合法（含 PNG 魔数）
  const pngBuf = renderDiffPng(okRes.diffData);
  assert.ok(pngBuf.length > 200);
  assert.deepEqual([...pngBuf.subarray(0, 8)], [137, 80, 78, 71, 13, 10, 26, 10]);
});

test("重复刻检测：相邻正常拐角不误报，同线回扫或重迭线段准确检出", () => {
  const normal = [
    { x1: 0, y1: 0, x2: 10, y2: 0 },
    { x1: 10, y1: 0, x2: 10, y2: 10 },
    { x1: 10, y1: 10, x2: 0, y2: 10 },
    { x1: 0, y1: 10, x2: 0, y2: 0 },
  ];
  assert.equal(detectDuplicateBurns(normal).duplicateLengthMm, 0);

  const backtrack = [
    { x1: 0, y1: 0, x2: 10, y2: 0 },
    { x1: 10, y1: 0, x2: 2, y2: 0 }, // 反向回扫 8 mm
  ];
  const d = detectDuplicateBurns(backtrack);
  assert.ok(Math.abs(d.duplicateLengthMm - 8) < 0.05, `应检出 8 mm 重复刻，实际 ${d.duplicateLengthMm}`);
});

test("内置用例集完整性：画板 / SVG / 文字 / 图片全覆盖且 ID 唯一", () => {
  const ids = new Set();
  const byCat = { draw: 0, svg: 0, text: 0, image: 0 };
  for (const c of BUILTIN_GEOMETRY_CASES) {
    assert.ok(c.id && !ids.has(c.id), `重复或空用例 ID: ${c.id}`);
    ids.add(c.id);
    byCat[c.category] = (byCat[c.category] || 0) + 1;
  }
  assert.ok(byCat.draw >= 8, `画板用例不足：${byCat.draw}`);
  assert.ok(byCat.svg >= 7, `SVG 用例不足：${byCat.svg}`);
  assert.ok(byCat.text >= 2, `文字用例不足：${byCat.text}`);
  assert.ok(byCat.image >= 1, `图片用例不足：${byCat.image}`);
});

test("画板解析几何参照物：r139 轮廓规则（白圆压深底描边、单独白框忽略）与合成不对称图", () => {
  const whiteOutlineCase = BUILTIN_GEOMETRY_CASES.find((c) => c.id === "draw_white_outline_r139");
  const oracle = buildAnalyticDrawOracle(whiteOutlineCase.scene, {
    vectorStyle: "outline",
    widthMm: whiteOutlineCase.widthMm,
    heightMm: whiteOutlineCase.heightMm,
  });
  assert.equal(oracle.kind, "outline");
  assert.equal(oracle.polylines.length, 2, "仅深底矩形与压在其上的白圆描边，单独白框与白线忽略");

  const img = buildAsymmetricTestImage(120, 90);
  assert.equal(img.width, 120);
  assert.equal(img.height, 90);
  assert.deepEqual([...img.pngBuffer.subarray(0, 8)], [137, 80, 78, 71, 13, 10, 26, 10]);
  // 验证不对称性：左上 F 区域有黑像素，左下角留白，右下孔心留白
  assert.equal(img.binaryMask[15 * 120 + 15], 1, "左上 F 竖杠应为黑");
  assert.equal(img.binaryMask[75 * 120 + 40], 0, "左下空白区应为白");
  assert.equal(img.binaryMask[65 * 120 + 88], 0, "右下带孔方块中心应为白孔");
  assert.equal(img.binaryMask[51 * 120 + 88], 1, "右下带孔方块上边框应为黑");
});

test("字体 SFNT 解析与提取：校验仓库夹具字体字形存在性", () => {
  const fixturePath = join(REPO_ROOT, "tests", "fixtures", "fonts", "geometry.ttf");
  if (existsSync(fixturePath)) {
    const buf = readFileSync(fixturePath);
    const hasA = extractStandaloneSfntFace(buf, "A");
    assert.ok(hasA && hasA.faceIndex === 0 && Buffer.isBuffer(hasA.sfntBuffer));
    const missingCjk = extractStandaloneSfntFace(buf, "回");
    assert.equal(missingCjk, null, "geometry.ttf 不含汉字，应返回 null");
  }
  const sysFont = findFontForGeometryTest("回R");
  if (sysFont) {
    assert.ok(Buffer.isBuffer(sysFont.sfntBuffer) && sysFont.sfntBuffer.length > 1000);
  }
});

test("CLI 参数校验、SVG 跳过内容提取与浏览器不可用检测", () => {
  const okCases = parseGeometryCliArgs(["--case", "draw_rect_outline,svg_evenodd_holes"]);
  assert.deepEqual(okCases.cases, ["draw_rect_outline", "svg_evenodd_holes"]);

  const okSvg = parseGeometryCliArgs(["--svg", "demo.svg", "--style", "cut", "--width", "35"]);
  assert.equal(okSvg.svgFile, "demo.svg");
  assert.equal(okSvg.style, "cut");
  assert.equal(okSvg.widthMm, 35);

  const okSc = parseGeometryCliArgs(["--self-check"]);
  assert.equal(okSc.selfCheck, true);
  assert.throws(() => parseGeometryCliArgs(["--self-check=true"]), (e) => e.exitCode === 4);

  assert.throws(() => parseGeometryCliArgs(["--case", "no_such_case"]), (e) => e.exitCode === 4);
  assert.throws(() => parseGeometryCliArgs(["--svg", "a.svg", "--case", "draw_rect_outline"]), (e) => e.exitCode === 4);
  assert.throws(() => parseGeometryCliArgs(["--style", "fill"]), (e) => e.exitCode === 4);
  assert.throws(() => parseGeometryCliArgs(["--svg", "a.svg", "--style", "invalid"]), (e) => e.exitCode === 4);
  assert.throws(() => parseGeometryCliArgs(["--svg", "a.svg", "--width", "-5"]), (e) => e.exitCode === 4);

  const skipped = extractSkippedSvgItems(
    { text: 2, image: 1, foreignObject: 1 },
    { skippedTextCount: 2, skippedTexts: ["标题", "副标题"], useDroppedExternal: 1, useDroppedCycle: 1 },
  );
  assert.equal(skipped.length, 5);
  assert.ok(skipped.every((it) => it.message.includes("没刻，原因是")));
  assert.ok(skipped[0].message.includes("标题"));

  const disabled = detectPlaywrightBrowser({ env: { MOSS_DISABLE_BROWSER: "1" } });
  assert.equal(disabled.available, false);
  const badExe = detectPlaywrightBrowser({ env: { PLAYWRIGHT_EXECUTABLE_PATH: "/nonexistent/chromium-missing-bin" } });
  assert.equal(badExe.available, false);

  // M3：旧 moss-host 产物对比源码时间戳的过期判定
  const fakeRoot = mkdtempSync(join(tmpdir(), "moss-m3-fresh-"));
  try {
    mkdirSync(join(fakeRoot, "crates", "laser-api", "src"), { recursive: true });
    mkdirSync(join(fakeRoot, "target", "debug"), { recursive: true });
    const srcFile = join(fakeRoot, "crates", "laser-api", "src", "lib.rs");
    const binFile = join(fakeRoot, "target", "debug", "moss-host");
    writeFileSync(srcFile, "// src\n", "utf8");
    writeFileSync(binFile, "bin", "utf8");

    const tOld = new Date("2026-12-26T01:00:00Z");
    const tNew = new Date("2026-12-26T02:00:00Z");
    utimesSync(binFile, tOld, tOld);
    utimesSync(srcFile, tNew, tNew);
    const stale = inspectHostBinaryFreshness(binFile, fakeRoot);
    assert.equal(stale.fresh, false, "源码比二进制新时必须判过期");
    assert.equal(stale.newestSourceRel, "crates/laser-api/src/lib.rs");
    assert.match(stale.reason, /已过期/);

    utimesSync(binFile, tNew, tNew);
    utimesSync(srcFile, tOld, tOld);
    const fresh = inspectHostBinaryFreshness(binFile, fakeRoot);
    assert.equal(fresh.fresh, true, "二进制不早于全部源码时判最新");
  } finally {
    rmSync(fakeRoot, { recursive: true, force: true });
  }
});

test("M4 真实 G-code 破坏自检辅助：对称判定区分对称与非对称图形，5 类变异均生成合法可解析 G-code", () => {
  // 对称矩形 -> isExpectedHorizontallySymmetric = true
  const symRect = [[[0, 0], [20, 0], [20, 10], [0, 10], [0, 0]]];
  const symExp = { kind: "outline", polylines: symRect, bounds: { minX: 0, minY: 0, maxX: 20, maxY: 10, width: 20, height: 10 } };
  const symCmp = compareGeometry({ expected: symExp, actualParsed: parseGcodeGeometry(gcodeFromPolylines(symRect)), sourceKind: "draw" });
  assert.equal(isExpectedHorizontallySymmetric(symCmp.diffData, symExp.bounds), true);

  // 非对称 F 形 -> isExpectedHorizontallySymmetric = false
  const asym = makeAsymmetricOutlineFixture();
  const asymExp = { kind: "outline", polylines: asym.polylines, bounds: asym.bounds };
  const cleanText = gcodeFromPolylines(asym.polylines);
  const cleanParsed = parseGcodeGeometry(cleanText);
  const asymCmp = compareGeometry({ expected: asymExp, actualParsed: cleanParsed, sourceKind: "draw" });
  assert.equal(isExpectedHorizontallySymmetric(asymCmp.diffData, asymExp.bounds), false);

  for (const kind of ["mirror_x", "scale_plus_3pct", "translate_1mm", "delete_burn_chunk", "add_extra_line"]) {
    const mutated = applyRealGcodeDestructiveMutation(cleanText, cleanParsed, kind);
    const mp = parseGcodeGeometry(mutated);
    const mc = compareGeometry({ expected: asymExp, actualParsed: mp, sourceKind: "draw" });
    assert.equal(mc.passed, false, `真实变异 ${kind} 必须判不通过`);
  }
});
