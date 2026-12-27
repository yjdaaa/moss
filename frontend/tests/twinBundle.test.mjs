import test from "node:test";
import assert from "node:assert/strict";
import * as THREE from "three";
import {
  MTPB_FLAG_HAS_RASTER,
  MTPB_FLAG_HAS_VECTOR,
  MTPB_FLAG_USES_AIR_ASSIST,
  MTPB_HEADER_BYTES,
  MTPB_MASK_1BIT,
  MTPB_MASK_U8,
  MTPB_MAX_RASTER_SIDE,
  MTPB_VERSION,
  align4,
  decodeTwinBundle,
  isMtpbBuffer,
  parseGcodeCompact,
} from "../src/twin/twinBundle.js";
import {
  computeStepTargetProgress,
  hasToolpathGeometry,
  parseGcodeToolpath,
  resolvePoseAtLine,
  resolvePoseAtProgress,
  resolveTwinLayerStatus,
  toolpathStepCount,
} from "../src/features/twin/twinState.js";
import { rebuildToolpathLines } from "../src/twin/buildToolpathLines.js";
import { clearAndDispose } from "../src/features/twin/threeDispose.js";

function buildRasterMtpbBuffer({ width, height, encoding = MTPB_MASK_1BIT, powerRatio = 0.6 }) {
  const rowCount = height;
  const maskLen = encoding === MTPB_MASK_1BIT ? Math.ceil((width * height) / 8) : width * height;
  const maskPadded = (maskLen + 3) & ~3;
  const totalBytes = MTPB_HEADER_BYTES + 32 + rowCount * 32 + maskPadded;
  const buf = new ArrayBuffer(totalBytes);
  const dv = new DataView(buf);
  const u8 = new Uint8Array(buf);
  u8.set([0x4d, 0x54, 0x50, 0x42], 0); // "MTPB"
  dv.setUint32(4, MTPB_VERSION, true);
  dv.setUint32(8, MTPB_FLAG_HAS_RASTER, true);
  dv.setUint32(12, rowCount * 4 + 10, true); // totalLines
  dv.setUint32(16, rowCount * 2, true); // laserLineCount
  dv.setFloat32(20, 1000, true); // powerScale
  dv.setFloat32(24, 0, true); // minX
  dv.setFloat32(28, width * 0.1 + 4, true); // maxX
  dv.setFloat32(32, 0, true); // minY
  dv.setFloat32(36, height * 0.1, true); // maxY
  dv.setFloat32(40, 0, true); // minZ
  dv.setFloat32(44, 0, true); // maxZ
  dv.setFloat32(48, 200, true); // totalLengthMm
  dv.setFloat32(52, 50, true); // rapidLengthMm
  dv.setFloat32(56, 150, true); // cutLengthMm
  dv.setFloat32(60, height * 0.5, true); // estimatedSeconds
  dv.setFloat32(64, height * 0.4, true); // cutSeconds
  dv.setFloat32(68, height * 0.1, true); // rapidSeconds
  dv.setUint32(72, 0, true); // vecSegCount
  dv.setUint32(76, width, true);
  dv.setUint32(80, height, true);
  dv.setUint32(84, rowCount, true);
  dv.setUint32(88, encoding, true);
  dv.setUint32(92, maskLen, true);

  let off = MTPB_HEADER_BYTES;
  dv.setFloat32(off, 2.0, true); // originXMm
  dv.setFloat32(off + 4, 0.0, true); // originYMm
  dv.setFloat32(off + 8, width * 0.1, true);
  dv.setFloat32(off + 12, height * 0.1, true);
  dv.setFloat32(off + 16, 0.1, true);
  dv.setFloat32(off + 20, powerRatio, true);
  dv.setFloat32(off + 24, 1800, true);
  dv.setFloat32(off + 28, 1, true); // passes
  off += 32;

  for (let r = 0; r < rowCount; r++) {
    const rev = r % 2 === 1;
    dv.setFloat32(off, r * 0.1, true);
    dv.setFloat32(off + 4, rev ? width * 0.1 + 4 : 0, true);
    dv.setFloat32(off + 8, rev ? 0 : width * 0.1 + 4, true);
    dv.setFloat32(off + 12, r * 0.5 + 0.05, true);
    dv.setFloat32(off + 16, (r + 1) * 0.5, true);
    dv.setUint32(off + 20, r, true);
    dv.setUint32(off + 24, 10 + r * 4, true);
    dv.setUint32(off + 28, (13 + r * 4) | (rev ? 0x80000000 : 0), true);
    off += 32;
  }

  // 在偶数像素打点，奇数像素留空
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if ((x + y) % 2 === 0) {
        const idx = y * width + x;
        if (encoding === MTPB_MASK_1BIT) {
          u8[off + (idx >> 3)] |= 1 << (idx & 7);
        } else {
          u8[off + idx] = 180;
        }
      }
    }
  }
  return buf;
}

test("decodeTwinBundle 正确解包 1-bit 与 8-bit 光栅 MTPB 并支持 O(log H) 时间/行号定位", () => {
  const buf1 = buildRasterMtpbBuffer({ width: 13, height: 6, encoding: MTPB_MASK_1BIT, powerRatio: 0.6 });
  assert.equal(isMtpbBuffer(buf1), true);
  const tp = decodeTwinBundle(buf1);
  assert.equal(hasToolpathGeometry(tp), true);
  assert.equal(tp.raster.width, 13);
  assert.equal(tp.raster.height, 6);
  assert.equal(tp.raster.maskU8.length, 78);
  assert.equal(tp.raster.maskU8[0], Math.round(0.6 * 255));
  assert.equal(tp.raster.maskU8[1], 0);
  assert.equal(tp.raster.rows.reverse[1], 1);

  const midPose = resolvePoseAtProgress(tp, 0.5);
  assert.ok(midPose.rasterGridRow >= 2 && midPose.rasterGridRow <= 3);
  assert.ok(midPose.rawLine.startsWith("G"));
  const linePose = resolvePoseAtLine(tp, 18);
  assert.equal(linePose.lineNumber, 18);
  assert.equal(linePose.rasterGridRow, 2);

  // 非法头或截断缓冲区应抛出明确错误
  assert.equal(isMtpbBuffer(new Uint8Array(10)), false);
  assert.throws(() => decodeTwinBundle(new Uint8Array(100)));

  // 8-bit 灰度模式直绑不丢灰度值
  const buf8 = buildRasterMtpbBuffer({ width: 10, height: 4, encoding: MTPB_MASK_U8 });
  const tp8 = decodeTwinBundle(buf8);
  assert.equal(tp8.raster.maskU8[0], 180);
  assert.equal(tp8.raster.maskU8[1], 0);
});

test("parseGcodeCompact 与 parseGcodeToolpath 数值一致，对齐固件词法（e 作新词）、多图层气泵及高密度光栅自动折叠", () => {
  const sample = [
    "; LAYER 1/2 engrave power=400/1000 feed=1200 passes=1 air=off",
    "G21",
    "G90",
    "M4 S0",
    "G0 X1e0 Y0",
    "G1 X11 Y0 S400 F1200",
    "; LAYER 2/2 cut power=900/1000 feed=300 passes=1 air=M8",
    "M8",
    "G1 X11 Y10 S900 F300",
    "M9",
    "M5",
    "M2",
  ].join("\n");

  const legacy = parseGcodeToolpath(sample, { powerScale: 1000 });
  const compact = parseGcodeCompact(sample, { powerScale: 1000 });
  assert.equal(compact.packed.count, legacy.segments.length);
  assert.equal(compact.usesAirAssist, true);
  assert.ok(Math.abs(compact.cutLengthMm - legacy.cutLengthMm) < 1e-3);
  assert.ok(Math.abs(compact.estimatedSeconds - legacy.estimatedSeconds) < 1e-3);

  const p2 = resolvePoseAtProgress(compact, 0.8);
  assert.equal(p2.layerIndex, 1);
  assert.equal(p2.coolantCommand, "M8");
  const layerStatus = resolveTwinLayerStatus({ toolpath: compact, pose: p2, driveMode: "sim" });
  assert.ok(layerStatus?.airText.includes("M8"));

  // 高密度纯水平光栅（>=4000 出光段）自动折叠为光栅位图掩码
  const lines = ["G21", "G90", "M4 S0"];
  for (let r = 0; r < 80; r++) {
    const y = (r * 0.1).toFixed(3);
    lines.push(`G0 X0.000 Y${y}`);
    for (let c = 0; c < 55; c++) {
      const x0 = (2 + c * 0.2).toFixed(3);
      const x1 = (2 + c * 0.2 + 0.1).toFixed(3);
      lines.push(`G1 X${x0} S0 F2000`, `G1 X${x1} S500`);
    }
    lines.push("G1 X15.000 S0");
  }
  lines.push("M5", "M2");
  const folded = parseGcodeCompact(lines.join("\n"), { powerScale: 1000 });
  assert.ok(folded.raster, "高密度纯水平光栅应自动折叠为 raster");
  assert.equal(folded.packed, null);
  assert.equal(folded.raster.rows.count, 80);
});

test("rebuildToolpathLines 光栅建 2 三角形 Shader+DataTexture，clearAndDispose 完整释放贴图显存", () => {
  const buf = buildRasterMtpbBuffer({ width: 17, height: 9, encoding: MTPB_MASK_1BIT });
  const tp = decodeTwinBundle(buf);
  const ctx = { toolpathGroup: new THREE.Group(), burn: null };
  rebuildToolpathLines(ctx, { toolpath: tp, matThick: 3, matName: "椴木板", showRapid: true });
  assert.ok(ctx.rasterMesh, "光栅模式应构建单平面 rasterMesh");
  const tex = ctx.rasterMesh.material.uniforms.uMaskTex.value;
  assert.equal(tex.unpackAlignment, 1, "非 4 字节对齐宽度必须设 unpackAlignment=1");
  assert.equal(ctx.rasterMesh.geometry.attributes.position.count, 4, "仅 2 个三角形（4 顶点）");

  const disposed = clearAndDispose(ctx.toolpathGroup);
  assert.equal(disposed.textures, 1, "uMaskTex DataTexture 必须被 clearAndDispose 释放");
  assert.equal(ctx.toolpathGroup.children.length, 0);
});

test("decodeTwinBundle 正确解码矢量 SoA MTPB 负载并构建单缓冲 GPU Shader", () => {
  const segCount = 2;
  const vecBytes = segCount * (6 * 4 + 4 + 4 + 4 + 4) + 4 * 2;
  const buf = new ArrayBuffer(MTPB_HEADER_BYTES + vecBytes);
  const dv = new DataView(buf);
  const u8 = new Uint8Array(buf);
  u8.set([0x4d, 0x54, 0x50, 0x42], 0);
  dv.setUint32(4, MTPB_VERSION, true);
  dv.setUint32(8, MTPB_FLAG_HAS_VECTOR | MTPB_FLAG_USES_AIR_ASSIST, true);
  dv.setUint32(12, 10, true);
  dv.setUint32(16, 2, true);
  dv.setFloat32(20, 1000, true);
  dv.setFloat32(24, 0, true);
  dv.setFloat32(28, 20, true);
  dv.setFloat32(32, 0, true);
  dv.setFloat32(36, 10, true);
  dv.setFloat32(48, 30, true);
  dv.setFloat32(56, 30, true);
  dv.setFloat32(60, 1.5, true);
  dv.setUint32(72, segCount, true);

  let off = MTPB_HEADER_BYTES;
  // endpoints[2*6]
  [0, 0, 0, 20, 0, 0, 20, 0, 0, 20, 10, 0].forEach((v, i) => dv.setFloat32(off + i * 4, v, true));
  off += segCount * 6 * 4;
  // cumSec
  dv.setFloat32(off, 1.0, true);
  dv.setFloat32(off + 4, 1.5, true);
  off += segCount * 4;
  // cumLen
  dv.setFloat32(off, 20, true);
  dv.setFloat32(off + 4, 30, true);
  off += segCount * 4;
  // lineNum
  dv.setUint32(off, 5, true);
  dv.setUint32(off + 4, 6, true);
  off += segCount * 4;
  // feedRate
  dv.setFloat32(off, 1200, true);
  dv.setFloat32(off + 4, 1200, true);
  off += segCount * 4;
  // powerU8 (padded to 4)
  u8[off] = 128;
  u8[off + 1] = 255;
  off += 4;
  // flagsU8 (bit0=cut, bit1=G1, bits2..3=M8, bits4..7=layer 0)
  u8[off] = 1 | 2 | (2 << 2);
  u8[off + 1] = 1 | 2 | (2 << 2);

  const tp = decodeTwinBundle(buf);
  assert.equal(tp.packed.count, 2);
  assert.equal(tp.usesAirAssist, true);
  const ctx = { toolpathGroup: new THREE.Group(), burn: null };
  rebuildToolpathLines(ctx, { toolpath: tp, matThick: 3, matName: "椴木板", showRapid: true });
  assert.ok(ctx.vectorCutLine, "矢量模式应构建单缓冲 vectorCutLine");
  assert.equal(ctx.vectorCutLine.geometry.attributes.position.count, 4);
  assert.equal(ctx.vectorCutLine.geometry.attributes.aCumSec.count, 4);

  // resolvePoseAtLine 必须为紧凑矢量合成可读 rawLine（与 resolvePoseAtProgress 一致）
  const linePose = resolvePoseAtLine(tp, 6);
  assert.match(linePose.rawLine, /^G1 X20\.000 Y10\.000 S1000 F1200$/);
});

test("parseGcodeCompact 对 300 DPI 光栅精确无裂纹折叠，拒绝自顶向下与 G0 行内拆段", () => {
  // 1. 300 DPI (25.4/300 = 0.084667mm) 交替 0.084/0.085：不出现空行裂纹
  const pitch = 25.4 / 300;
  const rows300 = ["; LAYER 1/1 image power=500/1000 feed=2000 passes=1 air=off", "G21", "G90", "M4 S0"];
  for (let r = 0; r < 180; r++) {
    const y = (r * pitch).toFixed(3);
    rows300.push(`G0 X0.000 Y${y}`);
    for (let c = 0; c < 25; c++) {
      const x0 = (1 + c * 2 * pitch).toFixed(3);
      const x1 = (1 + (c * 2 + 1) * pitch).toFixed(3);
      rows300.push(`G1 X${x0} S0 F2000`, `G1 X${x1} S500`);
    }
    rows300.push("G1 X10.000 S0");
  }
  rows300.push("M5", "M2");
  const tp300 = parseGcodeCompact(rows300.join("\n"), { powerScale: 1000 });
  assert.ok(tp300.raster, "300 DPI 光栅应成功折叠");
  assert.equal(tp300.raster.height, 180);
  assert.equal(tp300.raster.rows.count, 180);
  assert.equal(tp300.raster.passes, 1);
  for (let r = 0; r < 180; r++) {
    assert.equal(tp300.raster.rows.gridRow[r], r, `第 ${r} 行不得偏移或裂纹`);
  }

  // 2. 自顶向下扫描：拒绝折叠，防止 Shader 倒烧
  const topDown = ["G21", "G90", "M4 S0"];
  for (let r = 79; r >= 0; r--) {
    const y = (r * 0.1).toFixed(3);
    topDown.push(`G0 X0.000 Y${y}`);
    for (let c = 0; c < 55; c++) {
      const x0 = (2 + c * 0.2).toFixed(3);
      const x1 = (2 + c * 0.2 + 0.1).toFixed(3);
      topDown.push(`G1 X${x0} S0 F2000`, `G1 X${x1} S500`);
    }
  }
  topDown.push("M5", "M2");
  const tdTp = parseGcodeCompact(topDown.join("\n"), { powerScale: 1000 });
  assert.equal(tdTp.raster, null, "自顶向下光栅不得折叠为自底向上掩码");
  assert.ok(tdTp.packed?.count > 0);

  // 3. 同行 G0 跳白拆段：拒绝折叠，防止虚增 passes=2
  const splitG0 = ["G21", "G90", "M4 S0"];
  for (let r = 0; r < 80; r++) {
    const y = (r * 0.1).toFixed(3);
    splitG0.push(`G0 X0.000 Y${y}`);
    for (let c = 0; c < 30; c++) {
      splitG0.push(`G1 X${(1 + c * 0.2).toFixed(3)} S0 F2000`, `G1 X${(1 + c * 0.2 + 0.1).toFixed(3)} S500`);
    }
    splitG0.push("G0 X15.000");
    for (let c = 0; c < 30; c++) {
      splitG0.push(`G1 X${(16 + c * 0.2).toFixed(3)} S0 F2000`, `G1 X${(16 + c * 0.2 + 0.1).toFixed(3)} S500`);
    }
  }
  splitG0.push("M5", "M2");
  const spTp = parseGcodeCompact(splitG0.join("\n"), { powerScale: 1000 });
  assert.equal(spTp.raster, null, "同行 G0 拆段光栅不得折叠");
  assert.ok(spTp.packed?.count > 0);
});

test("computeStepTargetProgress 在光栅、紧凑矢量与 segments 三种形态下 +1 / -1 严格单调步进不卡死", () => {
  const sampleGcode = [
    "G21",
    "G90",
    "M4 S0",
    "G0 X0 Y0",
    "G1 X10 Y0 S500 F1200",
    "G1 X10 Y10 S500 F1200",
    "G1 X0 Y10 S500 F1200",
    "G1 X0 Y0 S500 F1200",
    "G0 X20 Y20",
    "M5",
    "M2",
  ].join("\n");

  const segTp = parseGcodeToolpath(sampleGcode, { powerScale: 1000 });
  const packedTp = parseGcodeCompact(sampleGcode, { powerScale: 1000 });
  const rasterTp = decodeTwinBundle(buildRasterMtpbBuffer({ width: 10, height: 6, encoding: MTPB_MASK_1BIT }));

  for (const [label, tp] of [
    ["segments", segTp],
    ["packed", packedTp],
    ["raster", rasterTp],
  ]) {
    const steps = toolpathStepCount(tp);
    assert.ok(steps >= 5, `${label} should have >=5 steps`);
    let p = 0;
    for (let k = 0; k < steps; k++) {
      const next = computeStepTargetProgress(tp, p, 1);
      assert.ok(next > p, `${label} step +1 #${k} must strictly advance (${p} -> ${next})`);
      p = next;
    }
    assert.ok(Math.abs(p - 1) < 1e-6, `${label} should reach end ratio 1`);

    for (let k = steps - 1; k >= 0; k--) {
      const prev = computeStepTargetProgress(tp, p, -1);
      assert.ok(prev < p, `${label} step -1 #${k} must strictly rewind (${p} -> ${prev})`);
      p = prev;
    }
    assert.equal(p, 0, `${label} should rewind cleanly back to 0`);
  }
});

test("decodeTwinBundle 在分配掩码前拒绝超大光栅尺寸，且 1-bit 掩码字节数不足时报错而非解出空白", () => {
  const patch = (buf, { width, height, maskLen }) => {
    const dv = new DataView(buf);
    if (width !== undefined) dv.setUint32(76, width, true);
    if (height !== undefined) dv.setUint32(80, height, true);
    if (maskLen !== undefined) dv.setUint32(92, maskLen, true);
    return buf;
  };
  const base = () => buildRasterMtpbBuffer({ width: 13, height: 6, encoding: MTPB_MASK_1BIT });

  // 单边超限：头里声明 0xFFFFFFFF 宽，若不先校验会直接 new Uint8Array(巨大)
  assert.throws(() => decodeTwinBundle(patch(base(), { width: 0xffffffff })), /单边上限/);
  assert.throws(() => decodeTwinBundle(patch(base(), { height: MTPB_MAX_RASTER_SIDE + 1 })), /单边上限/);
  // 单边合法但乘积过大
  assert.throws(
    () => decodeTwinBundle(patch(base(), { width: MTPB_MAX_RASTER_SIDE, height: MTPB_MAX_RASTER_SIDE })),
    /像素数/,
  );
  // 上限内的尺寸仍可通过尺寸校验（此处缓冲区远小于声明尺寸，由后续字节数校验拒绝，而不是分配）
  assert.throws(() => decodeTwinBundle(patch(base(), { width: 4096, height: 4096 })), /掩码字节数不足/);

  // 1-bit 掩码字节数小于 ceil(w*h/8)：13*6=78 像素需要 10 字节
  assert.throws(() => decodeTwinBundle(patch(base(), { maskLen: 9 })), /掩码字节数不足/);
  assert.throws(() => decodeTwinBundle(patch(base(), { maskLen: 0 })), /掩码字节数不足/);
  // 恰好 10 字节合法
  const ok = decodeTwinBundle(patch(base(), { maskLen: 10 }));
  assert.equal(ok.raster.maskU8.length, 78);
  assert.equal(ok.raster.maskU8[0], Math.round(0.6 * 255));
});

test("align4 对超过 2^31 的 u32 偏移不溢出，畸形掩码长度由越界校验拒绝而非抛原生 RangeError", () => {
  assert.equal(align4(0), 0);
  assert.equal(align4(1), 4);
  assert.equal(align4(4), 4);
  assert.equal(align4(5), 8);
  assert.equal(align4(0x7ffffffd), 0x80000000);
  assert.equal(align4(0x80000001), 0x80000004);
  assert.equal(align4(0xfffffffd), 0x100000000);
  assert.equal(align4(0xffffffff), 0x100000000);

  // 头里声明 0xFFFFFFFD 字节掩码：旧实现 align4 得 0，光栅段长度校验被绕过，随后 new Uint8Array 抛原生 RangeError
  const buf = buildRasterMtpbBuffer({ width: 13, height: 6, encoding: MTPB_MASK_1BIT });
  new DataView(buf).setUint32(92, 0xfffffffd, true);
  assert.throws(() => decodeTwinBundle(buf), /光栅段长度越界/);
});

test("parseGcodeCompact 与 parseGcodeToolpath 在 G20 英制、G92/G92.1 偏移、省略终点整圆、M5-S 不误点亮、词内注释/空白及非科学计数法 e 字地址上完全对齐", () => {
  const gcode = [
    "(header; with semicolon) $J=G91 X500 F9000",
    "[ESP700]/sd/X500Y400.gcode",
    "(note; esp) [ESP401]P=130 T=F V=999 X800",
    "G20 G90 F10",
    "G0 X1e2 Y0 (固件把 e 当新字母词 E2，X 仅走 1 英寸=25.4mm 而非 100 英寸)",
    "G92 X0 Y0",
    "M (c) 3 S 8 0 0",
    "G1 X 0(c)1 . 0 Y0",
    "M5",
    "S900",
    "G1 X2 Y0 (M5 之后单独 S>0 绝不点亮激光)",
    "M4",
    "G0 X2 Y1 (M4 在 G0 空移绝不出光)",
    "G92.1",
    "G2 I0.5 (省略 X/Y 终点的英制整圆，半径 12.7mm)",
    "(note; keep command) G1 X1 Y0 S500",
    "M5",
  ].join("\n");

  const compact = parseGcodeCompact(gcode, { powerScale: 1000 });
  const legacy = parseGcodeToolpath(gcode, { powerScale: 1000 });

  assert.equal(compact.laserLineCount, 3, "只有 M3 G1、M4 G2 整圆与末尾 M4 G1 三行真正出光");
  assert.equal(legacy.laserLineCount, 3);
  assert.ok(Math.abs(compact.cutLengthMm - legacy.cutLengthMm) < 0.05, `cutLength: ${compact.cutLengthMm} vs ${legacy.cutLengthMm}`);
  assert.ok(Math.abs(compact.rapidLengthMm - legacy.rapidLengthMm) < 0.05, `rapidLength: ${compact.rapidLengthMm} vs ${legacy.rapidLengthMm}`);
  assert.ok(Math.abs(compact.cutSeconds - legacy.cutSeconds) < 0.05, `cutSeconds: ${compact.cutSeconds} vs ${legacy.cutSeconds}`);
  assert.ok(Math.abs(compact.bounds.maxX - legacy.bounds.maxX) < 0.05);
  assert.ok(Math.abs(compact.bounds.maxX - 101.6) < 0.05, `G92(25.4) + 2in(50.8) + 整圆直径(25.4) 应精确为 101.6mm，且 $J= X500 已被忽略: ${compact.bounds.maxX}`);
});

test("parseGcodeCompact 与 parseGcodeToolpath 与后端同口径：只在行首跳过全角空格等非 ASCII 空白，行中间的让紧挨的字地址作废", () => {
  const gcode = [
    "G21 G90",
    "\u3000$J=G91 X500 F9000",
    "\u3000(c)\u3000[ESP700]/sd/X400Y300.gcode",
    "G0 X10 Y5",
    "M3 S500",
    "G1 X\u300020 Y5",
    "M5",
  ].join("\n");
  const compact = parseGcodeCompact(gcode, { powerScale: 1000 });
  const legacy = parseGcodeToolpath(gcode, { powerScale: 1000 });
  // 行首全角空格后的 $J= 与 [ESP700] 整行忽略；`X\u300020` 里的 X 读不到数字而作废（后端 for_each_firmware_word 同样如此），X 停在 10
  assert.ok(Math.abs(compact.bounds.maxX - 10) < 1e-6, `X 只到 10: ${compact.bounds.maxX}`);
  assert.ok(Math.abs(compact.bounds.maxX - legacy.bounds.maxX) < 1e-6, `大小文件解析器必须一致: ${compact.bounds.maxX} vs ${legacy.bounds.maxX}`);
  assert.ok(Math.abs(compact.bounds.maxY - 5) < 1e-6, `Y 只到 5: ${compact.bounds.maxY}`);
});
