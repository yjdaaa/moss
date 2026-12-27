import * as THREE from "three";
import { clearAndDispose } from "../shared/lib/threeDispose.js";
import { burnStyleFor } from "./stageVisuals.js";
import { stagePalette } from "./stagePalette.js";

const MAX_RAPID_SEGMENTS = 65_536;
const MAX_RAPID_ARROWS = 4_000;
const MAX_CANVAS_BURN_VECTOR_SEGS = 16_384;

const RASTER_VERT_SHADER = /* glsl */ `
varying vec2 vUv;
void main() {
  vUv = uv;
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
}
`;

const RASTER_FRAG_SHADER = /* glsl */ `
uniform sampler2D uMaskTex;
uniform float uRasterHeight;
uniform float uCurrentRow;
uniform float uHeadU;
uniform float uRowReversed;
uniform float uAllDone;
uniform vec3 uBurnColor;
uniform float uBurnBase;
uniform float uBurnGain;
uniform vec3 uTodoColor;
varying vec2 vUv;
void main() {
  float p = texture2D(uMaskTex, vUv).r;
  if (p < 0.005) discard;
  float rowIdx = floor(vUv.y * uRasterHeight);
  bool burned = (uAllDone > 0.5)
    || (rowIdx < uCurrentRow - 0.5)
    || (abs(rowIdx - uCurrentRow) < 0.5 && (uRowReversed > 0.5 ? vUv.x >= uHeadU : vUv.x <= uHeadU));
  if (burned) {
    float alpha = clamp(uBurnBase + uBurnGain * p, 0.0, 0.96);
    gl_FragColor = vec4(uBurnColor, alpha);
  } else {
    gl_FragColor = vec4(uTodoColor, 0.45 * clamp(0.4 + 0.6 * p, 0.0, 1.0));
  }
}
`;

const VECTOR_VERT_SHADER = /* glsl */ `
attribute float aCumSec;
attribute float aPower;
varying float vCumSec;
varying float vPower;
void main() {
  vCumSec = aCumSec;
  vPower = aPower;
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
}
`;

const VECTOR_FRAG_SHADER = /* glsl */ `
uniform float uCurrentSec;
uniform float uUseBurnCanvas;
uniform vec3 uBurnColor;
uniform float uBurnBase;
uniform float uBurnGain;
uniform vec3 uTodoColor;
varying float vCumSec;
varying float vPower;
void main() {
  if (vCumSec <= uCurrentSec) {
    if (uUseBurnCanvas > 0.5) discard;
    float alpha = clamp(uBurnBase + uBurnGain * vPower, 0.0, 0.98);
    gl_FragColor = vec4(uBurnColor, alpha);
  } else {
    gl_FragColor = vec4(uTodoColor, 0.55);
  }
}
`;

function downsampleMask2x(src, w, h) {
  const nw = Math.max(1, w >> 1);
  const nh = Math.max(1, h >> 1);
  const dst = new Uint8Array(nw * nh);
  for (let y = 0; y < nh; y++) {
    const sy = Math.min(h - 1, y * 2);
    const sy1 = Math.min(h - 1, sy + 1);
    const r0 = sy * w;
    const r1 = sy1 * w;
    const dOff = y * nw;
    for (let x = 0; x < nw; x++) {
      const sx = Math.min(w - 1, x * 2);
      const sx1 = Math.min(w - 1, sx + 1);
      const m = Math.max(src[r0 + sx], src[r0 + sx1], src[r1 + sx], src[r1 + sx1]);
      dst[dOff + x] = m;
    }
  }
  return { data: dst, width: nw, height: nh };
}

function addEnvelopeBox(ctx, toolpathGroup, bounds, matThick, palette) {
  if (!bounds || !(bounds.widthMm > 0.5 || bounds.heightMm > 0.5)) return;
  const by = matThick + 0.2;
  const boxGeo = new THREE.BufferGeometry().setFromPoints([
    new THREE.Vector3(bounds.minX, by, -bounds.minY),
    new THREE.Vector3(bounds.maxX, by, -bounds.minY),
    new THREE.Vector3(bounds.maxX, by, -bounds.minY),
    new THREE.Vector3(bounds.maxX, by, -bounds.maxY),
    new THREE.Vector3(bounds.maxX, by, -bounds.maxY),
    new THREE.Vector3(bounds.minX, by, -bounds.maxY),
    new THREE.Vector3(bounds.minX, by, -bounds.maxY),
    new THREE.Vector3(bounds.minX, by, -bounds.minY),
  ]);
  const boxLine = new THREE.LineSegments(
    boxGeo,
    new THREE.LineDashedMaterial({
      color: palette.envelopeColor,
      transparent: true,
      opacity: palette.envelopeOpacity,
      dashSize: 1.6,
      gapSize: 1.2,
      depthWrite: false,
    }),
  );
  boxLine.computeLineDistances();
  toolpathGroup.add(boxLine);
  ctx.envelopeLine = boxLine;
}

function addCometLine(ctx, toolpathGroup) {
  const cometMaxSegments = 24;
  const cometGeo = new THREE.BufferGeometry();
  cometGeo.setAttribute(
    "position",
    new THREE.Float32BufferAttribute(new Float32Array(cometMaxSegments * 6), 3),
  );
  const cometLine = new THREE.LineSegments(
    cometGeo,
    new THREE.LineBasicMaterial({
      color: 0xe4dcff,
      transparent: true,
      opacity: 0.9,
      blending: THREE.AdditiveBlending,
      depthWrite: false,
    }),
  );
  cometLine.position.y = 0.25;
  cometGeo.setDrawRange(0, 0);
  toolpathGroup.add(cometLine);
  ctx.cometLine = cometLine;
}

function addRapidAndArrowLines(ctx, toolpathGroup, rapidPositions, arrowPositions, showRapid, palette) {
  if (rapidPositions && rapidPositions.length > 0) {
    const rapidGeo = new THREE.BufferGeometry();
    rapidGeo.setAttribute("position", new THREE.BufferAttribute(rapidPositions, 3));
    const rapidLine = new THREE.LineSegments(
      rapidGeo,
      new THREE.LineDashedMaterial({
        color: palette.rapidColor,
        transparent: true,
        opacity: palette.rapidOpacity,
        dashSize: 1.8,
        gapSize: 1.4,
        depthWrite: false,
      }),
    );
    rapidLine.computeLineDistances();
    rapidLine.visible = Boolean(showRapid);
    toolpathGroup.add(rapidLine);
    ctx.rapidLine = rapidLine;
  }
  if (arrowPositions && arrowPositions.length > 0) {
    const arrowGeo = new THREE.BufferGeometry();
    arrowGeo.setAttribute("position", new THREE.BufferAttribute(arrowPositions, 3));
    const arrowLine = new THREE.LineSegments(
      arrowGeo,
      new THREE.LineBasicMaterial({
        color: palette.arrowColor,
        transparent: true,
        opacity: palette.arrowOpacity,
        depthWrite: false,
      }),
    );
    arrowLine.visible = Boolean(showRapid);
    toolpathGroup.add(arrowLine);
    ctx.arrowLine = arrowLine;
  }
}

/**
 * 构建三维刀路轨迹、包络虚线框、G0 空移虚线与方向箭头及实时尾迹（纯 Three.js，无 React 耦合）：
 * - 光栅刀路（`toolpath.raster`）：单张 2 三角形平面 + `DataTexture(RedFormat)` + GLSL 着色器实时切片烧灼（零 113 MB 线段 VBO、零 Canvas2D 重绘）；
 * - 矢量刀路（`toolpath.packed` / `toolpath.segments`）：单份 `BufferGeometry`（`position + aCumSec + aPower`）+ GLSL 着色器，显存减半且倒拖 O(1)。
 */
export function rebuildToolpathLines(
  ctx,
  { toolpath, matThick, matName = "", materialLook = null, minimal = false, showRapid },
) {
  if (!ctx) return;
  const { toolpathGroup } = ctx;
  clearAndDispose(toolpathGroup);
  ctx.rasterMesh = null;
  ctx.vectorCutLine = null;
  ctx.doneCutLine = null;
  ctx.todoCutLine = null;
  ctx.rapidLine = null;
  ctx.arrowLine = null;
  ctx.envelopeLine = null;
  ctx.cometLine = null;
  ctx.cutVertexPrefix = null;
  ctx.useCanvasBurnForVector = false;
  ctx.toolpathVersion = (ctx.toolpathVersion || 0) + 1;

  const palette = ctx.palette || stagePalette(ctx.theme || "dark");
  const style = burnStyleFor(matName, materialLook);
  const burnColor = new THREE.Vector3(style.vec[0], style.vec[1], style.vec[2]);
  const todoColor = new THREE.Vector3(palette.todoLineRgb[0], palette.todoLineRgb[1], palette.todoLineRgb[2]);
  const surfaceY = matThick + 0.45;
  const rapidY = matThick + 2.0;

  // =========================================================================
  // 分支 A：光栅位图 GPU 掩码着色器（仅 2 个三角形 + 1 张 R8 纹理）
  // =========================================================================
  if (toolpath?.raster?.rows?.count > 0) {
    if (!minimal) addEnvelopeBox(ctx, toolpathGroup, toolpath.bounds, matThick, palette);
    const r = toolpath.raster;
    const maxTex = Math.max(1024, ctx.renderer?.capabilities?.maxTextureSize || 4096);
    let texData = r.maskU8;
    let texW = r.width;
    let texH = r.height;
    while (texW > maxTex || texH > maxTex) {
      const next = downsampleMask2x(texData, texW, texH);
      texData = next.data;
      texW = next.width;
      texH = next.height;
    }

    const maskTex = new THREE.DataTexture(texData, texW, texH, THREE.RedFormat, THREE.UnsignedByteType);
    maskTex.magFilter = THREE.LinearFilter;
    maskTex.minFilter = THREE.LinearFilter;
    maskTex.generateMipmaps = false;
    maskTex.unpackAlignment = 1;
    maskTex.wrapS = THREE.ClampToEdgeWrapping;
    maskTex.wrapT = THREE.ClampToEdgeWrapping;
    maskTex.flipY = false;
    maskTex.needsUpdate = true;

    const planeGeo = new THREE.PlaneGeometry(Math.max(0.01, r.widthMm), Math.max(0.01, r.heightMm));
    planeGeo.rotateX(-Math.PI / 2);
    const rasterMat = new THREE.ShaderMaterial({
      uniforms: {
        uMaskTex: { value: maskTex },
        uRasterHeight: { value: r.height },
        uCurrentRow: { value: -1.0 },
        uHeadU: { value: 0.0 },
        uRowReversed: { value: 0.0 },
        uAllDone: { value: 0.0 },
        uBurnColor: { value: burnColor },
        uBurnBase: { value: style.base },
        uBurnGain: { value: style.gain },
        uTodoColor: { value: todoColor },
      },
      vertexShader: RASTER_VERT_SHADER,
      fragmentShader: RASTER_FRAG_SHADER,
      transparent: true,
      depthWrite: false,
      side: THREE.DoubleSide,
    });
    const rasterMesh = new THREE.Mesh(planeGeo, rasterMat);
    rasterMesh.position.set(
      r.originXMm + r.widthMm * 0.5,
      surfaceY + 0.04,
      -(r.originYMm + r.heightMm * 0.5),
    );
    rasterMesh.renderOrder = 2;
    toolpathGroup.add(rasterMesh);
    ctx.rasterMesh = rasterMesh;

    // 光栅行间采样 G0 空移线（上限 512 段，展示起针与换行空移且不膨胀 VBO）
    const rows = r.rows;
    const hopStride = Math.max(1, Math.ceil(rows.count / 512));
    const hopCount = Math.min(rows.count, Math.ceil(rows.count / hopStride));
    const rapidPos = new Float32Array(hopCount * 6);
    let rPtr = 0;
    let prevX = 0;
    let prevY = 0;
    for (let i = 0; i < rows.count; i += hopStride) {
      if (i > 0) {
        prevX = rows.xEndMm[i - 1];
        prevY = rows.yMm[i - 1];
      }
      rapidPos[rPtr++] = prevX;
      rapidPos[rPtr++] = rapidY;
      rapidPos[rPtr++] = -prevY;
      rapidPos[rPtr++] = rows.xStartMm[i];
      rapidPos[rPtr++] = rapidY;
      rapidPos[rPtr++] = -rows.yMm[i];
    }
    addRapidAndArrowLines(ctx, toolpathGroup, rapidPos.subarray(0, rPtr), null, showRapid, palette);
    addCometLine(ctx, toolpathGroup);
    return;
  }

  // =========================================================================
  // 分支 B：矢量单缓冲 GPU Shader（兼容 `toolpath.packed` 与旧 `toolpath.segments`）
  // =========================================================================
  const packed = toolpath?.packed?.count > 0 ? toolpath.packed : null;
  const segments = !packed && Array.isArray(toolpath?.segments) && toolpath.segments.length > 0
    ? toolpath.segments
    : null;
  const totalCount = packed ? packed.count : segments ? segments.length : 0;
  if (totalCount === 0) return;

  if (!minimal) addEnvelopeBox(ctx, toolpathGroup, toolpath.bounds, matThick, palette);

  let cutCount = 0;
  let rapidCount = 0;
  if (packed) {
    const fl = packed.flagsU8;
    for (let i = 0; i < totalCount; i++) {
      if ((fl[i] & 1) !== 0) cutCount += 1;
      else rapidCount += 1;
    }
  } else {
    for (let i = 0; i < totalCount; i++) {
      if (segments[i].laserOn) cutCount += 1;
      else rapidCount += 1;
    }
  }

  const rapidStride = rapidCount > MAX_RAPID_SEGMENTS ? Math.ceil(rapidCount / MAX_RAPID_SEGMENTS) : 1;
  const rapidAlloc = Math.min(rapidCount, Math.ceil(rapidCount / rapidStride));
  const cutPos = cutCount > 0 ? new Float32Array(cutCount * 6) : null;
  const cutCumSec = cutCount > 0 ? new Float32Array(cutCount * 2) : null;
  const cutPower = cutCount > 0 ? new Float32Array(cutCount * 2) : null;
  const rapidPos = rapidAlloc > 0 ? new Float32Array(rapidAlloc * 6) : null;
  const arrowBuf = rapidAlloc > 0 ? new Float32Array(Math.min(rapidAlloc, MAX_RAPID_ARROWS) * 12) : null;

  let cPosPtr = 0;
  let cAttrPtr = 0;
  let rPtr = 0;
  let aPtr = 0;
  let rapidSeen = 0;

  for (let i = 0; i < totalCount; i++) {
    let x0;
    let y0;
    let z0;
    let x1;
    let y1;
    let z1;
    let isCut;
    let pr;
    let prevSec;
    let endSec;
    let segLen;

    if (packed) {
      const b6 = i * 6;
      x0 = packed.endpoints[b6];
      y0 = packed.endpoints[b6 + 1];
      z0 = packed.endpoints[b6 + 2];
      x1 = packed.endpoints[b6 + 3];
      y1 = packed.endpoints[b6 + 4];
      z1 = packed.endpoints[b6 + 5];
      isCut = (packed.flagsU8[i] & 1) !== 0;
      pr = isCut ? packed.powerU8[i] / 255 : 0;
      prevSec = i > 0 ? packed.cumSec[i - 1] : 0;
      endSec = packed.cumSec[i];
      const prevLen = i > 0 ? packed.cumLen[i - 1] : 0;
      segLen = Math.max(0, packed.cumLen[i] - prevLen);
    } else {
      const s = segments[i];
      x0 = s.from.x;
      y0 = s.from.y;
      z0 = s.from.z || 0;
      x1 = s.to.x;
      y1 = s.to.y;
      z1 = s.to.z || 0;
      isCut = Boolean(s.laserOn);
      pr = Number(s.powerRatio) || 0.7;
      prevSec = i > 0 ? segments[i - 1].cumulativeSeconds : 0;
      endSec = s.cumulativeSeconds;
      segLen = s.lengthMm;
    }

    if (isCut) {
      cutPos[cPosPtr++] = x0;
      cutPos[cPosPtr++] = surfaceY + z0;
      cutPos[cPosPtr++] = -y0;
      cutPos[cPosPtr++] = x1;
      cutPos[cPosPtr++] = surfaceY + z1;
      cutPos[cPosPtr++] = -y1;
      cutCumSec[cAttrPtr] = prevSec;
      cutPower[cAttrPtr] = pr;
      cAttrPtr += 1;
      cutCumSec[cAttrPtr] = endSec;
      cutPower[cAttrPtr] = pr;
      cAttrPtr += 1;
    } else {
      if (rapidSeen % rapidStride === 0 && rPtr + 6 <= rapidPos.length) {
        const sy0 = rapidY + z0;
        const sy1 = rapidY + z1;
        rapidPos[rPtr++] = x0;
        rapidPos[rPtr++] = sy0;
        rapidPos[rPtr++] = -y0;
        rapidPos[rPtr++] = x1;
        rapidPos[rPtr++] = sy1;
        rapidPos[rPtr++] = -y1;

        if (segLen >= 4 && aPtr + 12 <= arrowBuf.length) {
          const mx = (x0 + x1) * 0.5;
          const my = (sy0 + sy1) * 0.5;
          const mz = -(y0 + y1) * 0.5;
          const dx = (x1 - x0) / segLen;
          const dz = -(y1 - y0) / segLen;
          const nx = -dz;
          const nz = dx;
          const aLen = Math.min(2.4, segLen * 0.22);
          const aWid = aLen * 0.55;
          arrowBuf[aPtr++] = mx;
          arrowBuf[aPtr++] = my;
          arrowBuf[aPtr++] = mz;
          arrowBuf[aPtr++] = mx - dx * aLen + nx * aWid;
          arrowBuf[aPtr++] = my;
          arrowBuf[aPtr++] = mz - dz * aLen + nz * aWid;
          arrowBuf[aPtr++] = mx;
          arrowBuf[aPtr++] = my;
          arrowBuf[aPtr++] = mz;
          arrowBuf[aPtr++] = mx - dx * aLen - nx * aWid;
          arrowBuf[aPtr++] = my;
          arrowBuf[aPtr++] = mz - dz * aLen - nz * aWid;
        }
      }
      rapidSeen += 1;
    }
  }

  // 小型矢量沿用木纹板面 Canvas2D 宽笔迹烧灼，超大规模矢量与无画布环境直走 GPU Shader 零重绘
  const useCanvasBurn = Boolean(ctx.burn && segments && segments.length <= MAX_CANVAS_BURN_VECTOR_SEGS);
  ctx.useCanvasBurnForVector = useCanvasBurn;

  if (cutPos) {
    const cutGeo = new THREE.BufferGeometry();
    cutGeo.setAttribute("position", new THREE.BufferAttribute(cutPos, 3));
    cutGeo.setAttribute("aCumSec", new THREE.BufferAttribute(cutCumSec, 1));
    cutGeo.setAttribute("aPower", new THREE.BufferAttribute(cutPower, 1));
    const cutMat = new THREE.ShaderMaterial({
      uniforms: {
        uCurrentSec: { value: -1.0 },
        uUseBurnCanvas: { value: useCanvasBurn ? 1.0 : 0.0 },
        uBurnColor: { value: burnColor },
        uBurnBase: { value: style.base },
        uBurnGain: { value: style.gain },
        uTodoColor: { value: todoColor },
      },
      vertexShader: VECTOR_VERT_SHADER,
      fragmentShader: VECTOR_FRAG_SHADER,
      transparent: true,
      depthWrite: false,
    });
    const vectorCutLine = new THREE.LineSegments(cutGeo, cutMat);
    vectorCutLine.position.y = 0.04;
    toolpathGroup.add(vectorCutLine);
    ctx.vectorCutLine = vectorCutLine;
  }

  addRapidAndArrowLines(
    ctx,
    toolpathGroup,
    rapidPos ? rapidPos.subarray(0, rPtr) : null,
    arrowBuf ? arrowBuf.subarray(0, aPtr) : null,
    showRapid,
    palette,
  );
  addCometLine(ctx, toolpathGroup);
}
