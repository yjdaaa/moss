// 三维数字孪生位姿与烧灼痕迹 / 激光束 / 尾迹增量同步纯逻辑。
import { clampCoord, updateBurnSurface } from "../../twin/stageVisuals.js";
import { stagePalette } from "../../twin/stagePalette.js";
import { isDirectHardwarePose } from "./twinState.js";

export function resetBurnCanvasToBase(burn, key) {
  if (!burn?.g2d || !burn.base) return;
  if (burn.key === key && burn.drawnSeg === 0 && !burn.partial) return;
  burn.g2d.globalCompositeOperation = "source-over";
  burn.g2d.drawImage(burn.base, 0, 0);
  burn.key = key;
  burn.drawnSeg = 0;
  burn.partial = null;
  burn.partialFrac = 0;
  burn.texture.needsUpdate = true;
}

export function updatePackedCometLine(cometLine, packed, activeLimit, pose, surfaceY, laserOn) {
  const posAttr = cometLine.geometry.getAttribute("position");
  const arr = posAttr.array;
  let remain = laserOn ? 12 : 0;
  let ptr = 0;
  let headX = Number(pose?.x) || 0;
  let headY = Number(pose?.y) || 0;
  const { endpoints, flagsU8 } = packed;
  for (let i = activeLimit - 1; i >= 0 && remain > 0 && ptr + 5 < arr.length; i--) {
    if ((flagsU8[i] & 1) === 0) break;
    const b6 = i * 6;
    const fx = endpoints[b6];
    const fy = endpoints[b6 + 1];
    const endX = i === activeLimit - 1 ? headX : endpoints[b6 + 3];
    const endY = i === activeLimit - 1 ? headY : endpoints[b6 + 4];
    const tz = endpoints[b6 + 5] || 0;
    const dx = endX - fx;
    const dy = endY - fy;
    const len = Math.hypot(dx, dy);
    if (len < 1e-6) continue;
    const k = Math.min(1, remain / len);
    const sx = endX - dx * k;
    const sy = endY - dy * k;
    const yy = surfaceY + tz + 0.2;
    arr[ptr++] = sx;
    arr[ptr++] = yy;
    arr[ptr++] = -sy;
    arr[ptr++] = endX;
    arr[ptr++] = yy;
    arr[ptr++] = -endY;
    remain -= len * k;
    headX = fx;
    headY = fy;
  }
  posAttr.needsUpdate = true;
  cometLine.geometry.setDrawRange(0, ptr / 3);
}

function updateSegmentCometLine(cometLine, segs, activeLimit, targetPose, surfaceY, laserOn) {
  const posAttr = cometLine.geometry.getAttribute("position");
  const arr = posAttr.array;
  let remain = laserOn ? 12 : 0;
  let ptr = 0;
  let headPt = { x: Number(targetPose?.x) || 0, y: Number(targetPose?.y) || 0 };
  for (let i = activeLimit - 1; i >= 0 && remain > 0 && ptr + 5 < arr.length; i--) {
    const s = segs[i];
    if (!s.laserOn) break;
    const end = i === activeLimit - 1 ? headPt : s.to;
    const dx = end.x - s.from.x;
    const dy = end.y - s.from.y;
    const len = Math.hypot(dx, dy);
    if (len < 1e-6) continue;
    const k = Math.min(1, remain / len);
    const start = { x: end.x - dx * k, y: end.y - dy * k };
    const yy = surfaceY + (s.to.z || 0) + 0.2;
    arr[ptr++] = start.x;
    arr[ptr++] = yy;
    arr[ptr++] = -start.y;
    arr[ptr++] = end.x;
    arr[ptr++] = yy;
    arr[ptr++] = -end.y;
    remain -= len * k;
    headPt = s.from;
  }
  posAttr.needsUpdate = true;
  cometLine.geometry.setDrawRange(0, ptr / 3);
}

/** 同步更新龙门架、激光头位置、刀路偏置、激光束与落点、十字游标、尾迹与 GPU/画布烧灼进度。 */
export function applyPoseToTwinScene(ctx, targetPose, {
  toolpath,
  state,
  orbit,
  applyCameraOrbit,
  syncInspectAttributes,
}) {
  if (!ctx) return;
  const curXMax = state.xMax;
  const curYMax = state.yMax;
  const curMatThick = state.matThick;
  const curOffsetX = state.offsetX;
  const curOffsetY = state.offsetY;
  const curTpOffX = state.toolpathOffsetX;
  const curTpOffY = state.toolpathOffsetY;
  const curTpScaleX = state.toolpathScaleX;
  const curTpScaleY = state.toolpathScaleY;
  const curFollow = state.followHead;

  // 实机遥测回传的 MPos/WPos 已是机台真实物理坐标，不再二次乘虚拟缩放或叠加虚拟木牌偏置；
  // 离线推演与纯断点行号映射才是相对木牌左下角的刀路局部坐标。
  const isDirectHardwareCoord = isDirectHardwarePose(targetPose);
  const localX = isDirectHardwareCoord ? (Number(targetPose?.x) || 0) : (Number(targetPose?.x) || 0) * curTpScaleX;
  const localY = isDirectHardwareCoord ? (Number(targetPose?.y) || 0) : (Number(targetPose?.y) || 0) * curTpScaleY;
  const pz = Number(targetPose?.z) || 0;
  const px = clampCoord(isDirectHardwareCoord ? localX : localX + curTpOffX, -10, curXMax + 10);
  const py = clampCoord(isDirectHardwareCoord ? localY : localY + curTpOffY, -10, curYMax + 10);
  const laserOn = Boolean(targetPose?.laserOn);
  const powerRatio = Math.min(1, Math.max(0, Number(targetPose?.powerRatio) || 0));
  ctx.laserOn = laserOn;
  ctx.powerRatio = powerRatio;

  if (ctx.toolpathGroup) {
    ctx.toolpathGroup.position.set(curTpOffX, 0, -curTpOffY);
    ctx.toolpathGroup.scale.set(curTpScaleX, 1, curTpScaleY);
  }
  syncInspectAttributes();

  ctx.gantryGroup.position.set(0, 0, -py);
  ctx.headGroup.position.set(px, pz, 0);
  if (
    ctx.ghostLevel < 0.99 &&
    (!Number.isFinite(ctx.lastShadowHeadX) ||
      Math.abs(px - ctx.lastShadowHeadX) > 1.2 ||
      Math.abs(py - ctx.lastShadowHeadY) > 1.2)
  ) {
    ctx.lastShadowHeadX = px;
    ctx.lastShadowHeadY = py;
    ctx.shadowDirty = true;
  }

  if (ctx.cursorXLine && ctx.cursorYLine) {
    const activePalette = ctx.palette || stagePalette(ctx.theme || "dark");
    ctx.cursorXLine.position.z = -py;
    ctx.cursorYLine.position.x = px;
    ctx.cursorXLine.material.color.setHex(laserOn ? activePalette.cursorFireColor : activePalette.cursorIdleColor);
    ctx.cursorXLine.material.opacity = laserOn ? 0.5 : 0.32;
  }
  if (ctx.headLedMat) {
    ctx.headLedMat.color.setHex(laserOn ? 0xa78bfa : 0x34d399);
  }

  const surfaceY = curMatThick + 0.45;
  const tipY = (ctx.nozzleTipY || 12) + pz;
  const beamLen = Math.max(1.5, tipY - surfaceY);
  const midY = surfaceY + beamLen / 2;

  // minimal 弹层切到「看图案」时隐藏龙门与机架，激光束和定位环在无激光头时不悬浮在空中
  const hideHeadFx = Boolean(ctx.minimal && ctx.ghostLevel > 0.55);
  ctx.beamCoreMesh.visible = laserOn && !hideHeadFx;
  ctx.beamHaloMesh.visible = laserOn && !hideHeadFx;
  ctx.spotGlow.visible = laserOn;
  ctx.spotRingMesh.visible = !laserOn && !hideHeadFx;
  ctx.spotCenterMesh.visible = !laserOn && !hideHeadFx;

  ctx.spotRingMesh.position.set(px, surfaceY + 0.15, -py);
  ctx.spotCenterMesh.position.set(px, surfaceY + 0.18, -py);

  if (laserOn) {
    const beamScale = 0.8 + powerRatio * 0.9;
    ctx.beamCoreMesh.position.set(px, midY, -py);
    ctx.beamCoreMesh.scale.set(beamScale, beamLen, beamScale);
    ctx.beamHaloMesh.material.opacity = 0.22 + powerRatio * 0.3;
    ctx.beamHaloMesh.position.set(px, midY, -py);
    ctx.beamHaloMesh.scale.set(beamScale, beamLen, beamScale);
    ctx.spotGlow.position.set(px, surfaceY + 0.6, -py);
    ctx.spotPointLight.position.set(px, surfaceY + 6, -py);
    ctx.spotPointLight.intensity = 20 + powerRatio * 40;
  } else {
    ctx.spotPointLight.intensity = 0;
  }

  // 1. 光栅 GPU 着色器路径（O(1) 4 个标量 Uniform，零 Canvas2D 重绘）
  if (ctx.rasterMesh && toolpath?.raster) {
    const u = ctx.rasterMesh.material.uniforms;
    u.uCurrentRow.value = targetPose?.rasterGridRow ?? -1;
    u.uHeadU.value = targetPose?.rasterHeadU ?? 0;
    u.uRowReversed.value = targetPose?.rasterRowReversed ? 1.0 : 0.0;
    u.uAllDone.value = targetPose?.rasterAllDone ? 1.0 : 0.0;
    if (ctx.burn) {
      resetBurnCanvasToBase(ctx.burn, `raster|${ctx.toolpathVersion || 0}`);
    }
    if (ctx.cometLine) {
      const posAttr = ctx.cometLine.geometry.getAttribute("position");
      const arr = posAttr.array;
      const rIdx = targetPose?.rasterRowIndex ?? -1;
      if (laserOn && rIdx >= 0 && rIdx < toolpath.raster.rows.count) {
        const curX = Number(targetPose?.x) || 0;
        const curY = Number(targetPose?.y) || 0;
        const rowStart = toolpath.raster.rows.xStartMm[rIdx];
        const rev = Boolean(toolpath.raster.rows.reverse[rIdx]);
        const tailX = rev ? Math.min(rowStart, curX + 12) : Math.max(rowStart, curX - 12);
        const yy = surfaceY + 0.2;
        arr[0] = tailX;
        arr[1] = yy;
        arr[2] = -curY;
        arr[3] = curX;
        arr[4] = yy;
        arr[5] = -curY;
        posAttr.needsUpdate = true;
        ctx.cometLine.geometry.setDrawRange(0, 2);
      } else {
        ctx.cometLine.geometry.setDrawRange(0, 0);
      }
    }
  } else if (ctx.vectorCutLine) {
    // 2. 矢量单缓冲 GPU Shader 路径（小型矢量叠加板面 Canvas2D，大矢量纯 GPU 着色）
    const u = ctx.vectorCutLine.material.uniforms;
    u.uCurrentSec.value = (targetPose?.progressRatio ?? 0) <= 0
      ? -1.0
      : (Number(targetPose?.elapsedSeconds) || 0) + 1e-4;
    u.uUseBurnCanvas.value = ctx.useCanvasBurnForVector ? 1.0 : 0.0;

    if (toolpath?.packed?.count > 0) {
      if (ctx.burn) {
        resetBurnCanvasToBase(ctx.burn, `packed|${ctx.toolpathVersion || 0}`);
      }
      if (ctx.cometLine) {
        const completedIdx = Math.min(toolpath.packed.count, targetPose?.completedSegmentCount ?? 0);
        const activeLimit = Math.min(
          toolpath.packed.count,
          completedIdx + ((targetPose?.activeSegmentFraction || 0) > 0 ? 1 : 0),
        );
        updatePackedCometLine(ctx.cometLine, toolpath.packed, activeLimit, targetPose, surfaceY, laserOn);
      }
    } else if (toolpath?.segments?.length > 0) {
      const segs = toolpath.segments;
      const completedIdx = Math.min(segs.length, targetPose?.completedSegmentCount ?? 0);
      const activeLimit = Math.min(
        segs.length,
        completedIdx + ((targetPose?.activeSegmentFraction || 0) > 0 ? 1 : 0),
      );
      if (ctx.burn && ctx.useCanvasBurnForVector) {
        const burn = ctx.burn;
        const relX = curTpOffX - curOffsetX;
        const relY = curTpOffY - curOffsetY;
        const key = `${ctx.toolpathVersion || 0}|${relX}|${relY}|${curTpScaleX}|${curTpScaleY}`;
        updateBurnSurface(burn, {
          segs,
          completed: completedIdx,
          activeFraction: Number(targetPose?.activeSegmentFraction) || 0,
          key,
          mapX: (x) => (relX + x * curTpScaleX) * (burn.pxPerMmX ?? burn.pxPerMm),
          mapY: (y) => burn.canvas.height - (relY + y * curTpScaleY) * (burn.pxPerMmY ?? burn.pxPerMm),
        });
      } else if (ctx.burn) {
        resetBurnCanvasToBase(ctx.burn, `gpu-vec|${ctx.toolpathVersion || 0}`);
      }
      if (ctx.cometLine) {
        updateSegmentCometLine(ctx.cometLine, segs, activeLimit, targetPose, surfaceY, laserOn);
      }
    }
  } else if (ctx.burn) {
    resetBurnCanvasToBase(ctx.burn, `empty|${ctx.toolpathVersion || 0}`);
  }

  if (curFollow) {
    orbit.goal = null;
    orbit.target.set(px, surfaceY, -py);
    applyCameraOrbit();
  }
}
