#!/usr/bin/env node
// 数字孪生前端纯计算性能回归基准：
// 1. 测量原始文本紧缩解析（本地 .gcode 导入路径）与 Three.js GPU 几何/纹理构建 + 300 帧回放 + 100 次随机倒拖耗时及内存；
// 2. 测量后端 MTPB v1 二进制刀路包（/api/twin/bundle 路径）解包 + GPU 构图 + 300 帧回放 + 100 次随机倒拖耗时及内存。
// 用法：node --expose-gc scripts/bench-twin.mjs
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { performance } from "node:perf_hooks";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const threeUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/node_modules/three/build/three.module.js")).href;
const twinStateUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/src/features/twin/twinState.js")).href;
const bundleUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/src/twin/twinBundle.js")).href;
const linesUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/src/twin/buildToolpathLines.js")).href;

const THREE = await import(threeUrl);
const { parseGcodeToolpath, resolvePoseAtProgress } = await import(twinStateUrl);
const {
  MTPB_FLAG_HAS_RASTER,
  MTPB_HEADER_BYTES,
  MTPB_MASK_1BIT,
  MTPB_VERSION,
  decodeTwinBundle,
} = await import(bundleUrl);
const { rebuildToolpathLines } = await import(linesUrl);

function mb(bytes) {
  return (bytes / (1024 * 1024)).toFixed(2);
}

/** 合成确定性蛇形光栅 G-code（模拟 1000² / 2000² 高密度抖动照片刀路）。 */
function generateSyntheticRasterGcode(rows, runsPerRow, pixelMm = 0.1) {
  const lines = [
    "; Synthetic raster benchmark",
    "G21",
    "G90",
    "G92 X0 Y0 Z0",
    "M4 S0",
    "G0 F3000",
  ];
  let first = true;
  for (let r = 0; r < rows; r += 1) {
    const y = (r * pixelMm).toFixed(3);
    const rev = r % 2 === 1;
    const maxX = (runsPerRow * 2 * pixelMm + 4).toFixed(3);
    lines.push(`G0 X${rev ? maxX : "0.000"} Y${y}`);
    for (let k = 0; k < runsPerRow; k += 1) {
      const idx = rev ? runsPerRow - 1 - k : k;
      const x0 = (2 + idx * 2 * pixelMm).toFixed(3);
      const x1 = (2 + (idx * 2 + 1) * pixelMm).toFixed(3);
      const fPart = first ? " F3000" : "";
      first = false;
      lines.push(`G1 X${rev ? x1 : x0} S0${fPart}`);
      lines.push(`G1 X${rev ? x0 : x1} S600`);
    }
    lines.push(`G1 X${rev ? "0.000" : maxX} S0`);
  }
  lines.push("M5", "M2");
  return `${lines.join("\n")}\n`;
}

/** 合成与后端 /api/twin/bundle 完全同构的 MTPB v1 1-bit 光栅二进制包（1000² / 2000²）。 */
function generateSyntheticMtpbRaster(width, height, pixelMm = 0.1) {
  const maskLen = Math.ceil((width * height) / 8);
  const maskPadded = (maskLen + 3) & ~3;
  const buf = new ArrayBuffer(MTPB_HEADER_BYTES + 32 + height * 32 + maskPadded);
  const dv = new DataView(buf);
  const u8 = new Uint8Array(buf);
  u8.set([0x4d, 0x54, 0x50, 0x42], 0);
  dv.setUint32(4, MTPB_VERSION, true);
  dv.setUint32(8, MTPB_FLAG_HAS_RASTER, true);
  dv.setUint32(12, height * 1140, true);
  dv.setUint32(16, height * 570, true);
  dv.setFloat32(20, 1000, true);
  dv.setFloat32(24, 0, true);
  dv.setFloat32(28, width * pixelMm + 4, true);
  dv.setFloat32(32, 0, true);
  dv.setFloat32(36, height * pixelMm, true);
  dv.setFloat32(48, height * (width * pixelMm + 4), true);
  dv.setFloat32(56, height * width * pixelMm * 0.5, true);
  dv.setFloat32(60, height * 0.4, true);
  dv.setUint32(72, 0, true);
  dv.setUint32(76, width, true);
  dv.setUint32(80, height, true);
  dv.setUint32(84, height, true);
  dv.setUint32(88, MTPB_MASK_1BIT, true);
  dv.setUint32(92, maskLen, true);

  let off = MTPB_HEADER_BYTES;
  dv.setFloat32(off, 2.0, true);
  dv.setFloat32(off + 4, 0.0, true);
  dv.setFloat32(off + 8, width * pixelMm, true);
  dv.setFloat32(off + 12, height * pixelMm, true);
  dv.setFloat32(off + 16, pixelMm, true);
  dv.setFloat32(off + 20, 0.6, true);
  dv.setFloat32(off + 24, 3000, true);
  dv.setFloat32(off + 28, 1, true);
  off += 32;
  for (let r = 0; r < height; r++) {
    const rev = r % 2 === 1;
    dv.setFloat32(off, r * pixelMm, true);
    dv.setFloat32(off + 4, rev ? width * pixelMm + 4 : 0, true);
    dv.setFloat32(off + 8, rev ? 0 : width * pixelMm + 4, true);
    dv.setFloat32(off + 12, r * 0.4 + 0.01, true);
    dv.setFloat32(off + 16, (r + 1) * 0.4, true);
    dv.setUint32(off + 20, r, true);
    dv.setUint32(off + 24, 10 + r * 1000, true);
    dv.setUint32(off + 28, (1009 + r * 1000) | (rev ? 0x80000000 : 0), true);
    off += 32;
  }
  u8.fill(0xaa, off, off + maskLen);
  return buf;
}

function measureGpuBytes(group) {
  let geoBytes = 0;
  let texBytes = 0;
  group.traverse((obj) => {
    if (obj.geometry) {
      for (const attr of Object.values(obj.geometry.attributes)) {
        geoBytes += attr.array.byteLength;
      }
    }
    const mats = Array.isArray(obj.material) ? obj.material : obj.material ? [obj.material] : [];
    for (const mat of mats) {
      if (mat?.uniforms) {
        for (const u of Object.values(mat.uniforms)) {
          if (u?.value?.isTexture && u.value.image?.data?.byteLength) {
            texBytes += u.value.image.data.byteLength;
          }
        }
      }
    }
  });
  return { geoBytes, texBytes };
}

function runTextCase(label, rows, runsPerRow) {
  const text = generateSyntheticRasterGcode(rows, runsPerRow);
  const lineCount = text.split("\n").length;
  if (global.gc) global.gc();
  const m0 = process.memoryUsage();
  const t0 = performance.now();
  const tp = parseGcodeToolpath(text, { powerScale: 1000 });
  const tParse = performance.now() - t0;
  const m1 = process.memoryUsage();

  const ctx = { toolpathGroup: new THREE.Group(), burn: null };
  const t1 = performance.now();
  rebuildToolpathLines(ctx, { toolpath: tp, matThick: 3, matName: "椴木板", showRapid: true });
  const tBuild = performance.now() - t1;
  const m2 = process.memoryUsage();
  const { geoBytes, texBytes } = measureGpuBytes(ctx.toolpathGroup);

  const t2 = performance.now();
  let sumX = 0;
  for (let i = 0; i < 300; i += 1) {
    sumX += resolvePoseAtProgress(tp, i / 300).x;
  }
  const tPose = performance.now() - t2;

  console.log(
    `[Twin Text ${label}] gcode=${mb(Buffer.byteLength(text))}MB lines=${lineCount} | ` +
    `parse=${tParse.toFixed(1)}ms (+${mb(m1.heapUsed - m0.heapUsed)}MB heap) | ` +
    `build=${tBuild.toFixed(2)}ms (VBO=${mb(geoBytes)}MB Tex=${mb(texBytes)}MB) | ` +
    `pose300=${tPose.toFixed(2)}ms | rss=${mb(m2.rss)}MB (chk=${sumX.toFixed(0)})`,
  );
}

function runMtpbCase(label, width, height) {
  const buf = generateSyntheticMtpbRaster(width, height);
  if (global.gc) global.gc();
  const m0 = process.memoryUsage();
  const t0 = performance.now();
  const tp = decodeTwinBundle(buf);
  const tDecode = performance.now() - t0;
  const m1 = process.memoryUsage();

  const ctx = { toolpathGroup: new THREE.Group(), burn: null };
  const t1 = performance.now();
  rebuildToolpathLines(ctx, { toolpath: tp, matThick: 3, matName: "椴木板", showRapid: true });
  const tBuild = performance.now() - t1;
  const m2 = process.memoryUsage();
  const { geoBytes, texBytes } = measureGpuBytes(ctx.toolpathGroup);

  const t2 = performance.now();
  let sumX = 0;
  for (let i = 0; i < 300; i += 1) {
    sumX += resolvePoseAtProgress(tp, i / 300).x;
  }
  const tPose = performance.now() - t2;

  // 100 次随机跳转/倒拖（直接更新 GPU Shader Uniform，零重绘）
  const t3 = performance.now();
  const u = ctx.rasterMesh.material.uniforms;
  for (let i = 0; i < 100; i += 1) {
    const p = ((i * 37) % 100) / 100;
    const pose = resolvePoseAtProgress(tp, p);
    u.uCurrentRow.value = pose.rasterGridRow ?? -1;
    u.uHeadU.value = pose.rasterHeadU ?? 0;
    u.uRowReversed.value = pose.rasterRowReversed ? 1 : 0;
    u.uAllDone.value = pose.rasterAllDone ? 1 : 0;
    sumX += pose.x;
  }
  const tScrub = performance.now() - t3;

  console.log(
    `[Twin MTPB ${label}] wire=${mb(buf.byteLength)}MB | ` +
    `decode=${tDecode.toFixed(2)}ms (+${mb(m1.heapUsed - m0.heapUsed)}MB heap) | ` +
    `build=${tBuild.toFixed(2)}ms (VBO=${mb(geoBytes)}MB Tex=${mb(texBytes)}MB) | ` +
    `pose300=${tPose.toFixed(2)}ms | scrub100=${tScrub.toFixed(2)}ms | rss=${mb(m2.rss)}MB (chk=${sumX.toFixed(0)})`,
  );
}

runMtpbCase("R1 1000x1000", 1000, 1000);
runMtpbCase("R2 2000x2000", 2000, 2000);
runTextCase("R1 ~720k lines", 1000, 359);
runTextCase("R2 ~2.29M lines", 2000, 571);
