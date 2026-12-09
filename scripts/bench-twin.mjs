#!/usr/bin/env node
// 数字孪生前端纯计算性能回归基准：测量 G-code 解析、Three.js 几何构建与回放查询耗时及内存占用。
// 用法：node --expose-gc scripts/bench-twin.mjs
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { performance } from "node:perf_hooks";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const threeUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/node_modules/three/build/three.module.js")).href;
const twinStateUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/src/twinState.js")).href;
const linesUrl = pathToFileURL(resolve(REPO_ROOT, "frontend/src/twin/buildToolpathLines.js")).href;

const THREE = await import(threeUrl);
const { parseGcodeToolpath, resolvePoseAtProgress } = await import(twinStateUrl);
const { rebuildToolpathLines } = await import(linesUrl);

function mb(bytes) {
  return (bytes / (1024 * 1024)).toFixed(1);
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

function runCase(label, rows, runsPerRow) {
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
  rebuildToolpathLines(ctx, { toolpath: tp, matThick: 3, showRapid: true });
  const tBuild = performance.now() - t1;
  const m2 = process.memoryUsage();

  let geoBytes = 0;
  ctx.toolpathGroup.traverse((obj) => {
    if (obj.geometry) {
      for (const attr of Object.values(obj.geometry.attributes)) {
        geoBytes += attr.array.byteLength;
      }
    }
  });

  const t2 = performance.now();
  let sumX = 0;
  for (let i = 0; i < 300; i += 1) {
    sumX += resolvePoseAtProgress(tp, i / 300).x;
  }
  const tPose = performance.now() - t2;

  console.log(
    `[Twin ${label}] gcode=${mb(Buffer.byteLength(text))}MB lines=${lineCount} | ` +
    `parse=${tParse.toFixed(1)}ms (+${mb(m1.heapUsed - m0.heapUsed)}MB heap) | ` +
    `build=${tBuild.toFixed(1)}ms (VBO=${mb(geoBytes)}MB) | ` +
    `pose300=${tPose.toFixed(2)}ms | rss=${mb(m2.rss)}MB (chk=${sumX.toFixed(0)})`,
  );
}

runCase("R1 ~720k lines", 1000, 359);
runCase("R2 ~2.29M lines", 2000, 571);
