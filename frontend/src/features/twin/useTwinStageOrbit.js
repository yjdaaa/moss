// 三维数字孪生相机轨道控制、预设视角切换、指针拖拽/双指缩放与 DOM 调试属性同步。
import { useCallback, useRef } from "react";
import * as THREE from "three";
import { CAMERA_PRESETS, DEFAULT_PRESET } from "../../twin/stageVisuals.js";
import { pointerSpread, zoomOrbit } from "./twinStageScene.js";

export function useTwinStageOrbit({
  stageWrapRef,
  mountRef,
  sceneRef,
  latestRef,
  toolpathRef,
  sceneBuildCountRef,
  initialPreset,
  minimal,
  toolpath,
  matWidth,
  matHeight,
  matThick,
  xMax,
  yMax,
  offsetX,
  offsetY,
  setActivePreset,
}) {
  // 计算刀路/工作区的视觉中心与最佳观察跨度（聚焦整块材料板材，方便观察文字在材料内的移动）
  const getFocusBox = useCallback(() => {
    const b = toolpath?.bounds;
    if (b && (b.widthMm > 1 || b.heightMm > 1)) {
      const cx = offsetX + matWidth * 0.5;
      const cy = offsetY + matHeight * 0.5;
      const span = Math.max(b.widthMm, b.heightMm, matWidth, matHeight, 80);
      return { cx, cy, span };
    }
    return {
      cx: xMax * 0.5,
      cy: yMax * 0.5,
      span: Math.max(xMax, yMax, 100),
    };
  }, [toolpath, matWidth, matHeight, xMax, yMax, offsetX, offsetY]);

  // 相机轨道参数 ref
  const orbitRef = useRef({
    theta: CAMERA_PRESETS[initialPreset].theta,
    phi: CAMERA_PRESETS[initialPreset].phi,
    distance: 340,
    target: new THREE.Vector3(50, 28, -50),
    // 视角切换的目标；动画循环每帧向目标插值，拖拽时清空
    goal: null,
    dragging: false,
    // 按下的触点（指针编号 → 位置）；两个触点时按间距缩放
    pointers: new Map(),
    panMode: false,
    lastX: 0,
    lastY: 0,
  });

  const syncInspectAttributes = useCallback(() => {
    const el = stageWrapRef.current;
    const ctx = sceneRef.current;
    if (!el) return;
    const orb = orbitRef.current;
    el.dataset.cameraTheta = orb.theta.toFixed(4);
    el.dataset.cameraPhi = orb.phi.toFixed(4);
    el.dataset.cameraDistance = orb.distance.toFixed(2);
    el.dataset.sceneBuilds = String(sceneBuildCountRef.current);
    const p = latestRef.current;
    if (ctx && p) {
      const sx = ctx.toolpathGroup?.scale?.x ?? p.toolpathScaleX ?? 1;
      const sy = ctx.toolpathGroup?.scale?.z ?? p.toolpathScaleY ?? 1;
      const ox = ctx.toolpathGroup?.position?.x ?? p.toolpathOffsetX ?? 0;
      const oy = -(ctx.toolpathGroup?.position?.z ?? -(p.toolpathOffsetY ?? 0));
      el.dataset.toolpathScaleX = Number(sx).toFixed(4);
      el.dataset.toolpathScaleY = Number(sy).toFixed(4);
      const b = toolpathRef.current?.bounds;
      if (b) {
        const wx0 = ox + b.minX * sx;
        const wx1 = ox + b.maxX * sx;
        const wy0 = oy + b.minY * sy;
        const wy1 = oy + b.maxY * sy;
        el.dataset.toolpathWorldBox = `${wx0.toFixed(2)},${wx1.toFixed(2)},${wy0.toFixed(2)},${wy1.toFixed(2)}`;
      }
      const slabX0 = p.offsetX ?? 0;
      const slabY0 = p.offsetY ?? 0;
      const slabW = p.matWidth ?? 0;
      const slabH = p.matHeight ?? 0;
      el.dataset.slabWorldBox = `${slabX0.toFixed(2)},${(slabX0 + slabW).toFixed(2)},${slabY0.toFixed(2)},${(slabY0 + slabH).toFixed(2)}`;
    }
  }, [stageWrapRef, sceneRef, sceneBuildCountRef, latestRef, toolpathRef]);

  const applyCameraOrbit = useCallback(() => {
    const ctx = sceneRef.current;
    if (!ctx) return;
    const { camera } = ctx;
    const orb = orbitRef.current;
    const sinPhi = Math.sin(orb.phi);
    const cosPhi = Math.cos(orb.phi);
    const sinTheta = Math.sin(orb.theta);
    const cosTheta = Math.cos(orb.theta);

    camera.position.set(
      orb.target.x + orb.distance * sinPhi * sinTheta,
      orb.target.y + orb.distance * cosPhi,
      orb.target.z + orb.distance * sinPhi * cosTheta,
    );
    camera.lookAt(orb.target);
    syncInspectAttributes();
    ctx.requestRender?.();
  }, [sceneRef, syncInspectAttributes]);

  const selectPreset = useCallback((presetKey, { instant = false } = {}) => {
    const key = CAMERA_PRESETS[presetKey] ? presetKey : DEFAULT_PRESET;
    const preset = CAMERA_PRESETS[key];
    setActivePreset(key);
    const container = mountRef.current;
    const w = container?.clientWidth || 640;
    const h = container?.clientHeight || 420;
    const aspect = Math.max(0.45, w / Math.max(1, h));
    // 竖屏窄视口按水平视野自动拉远，避免整机左右导轨或大木板被裁边
    const narrowFactor = minimal && aspect < 1.15 ? Math.min(1.82, 1.08 / aspect) : 1;
    let distance;
    let target;
    let presetTheta = preset.theta;
    let presetPhi = preset.phi;
    if (key === "fit") {
      const { cx, cy, span } = getFocusBox();
      const fitScale = minimal ? 2.15 : preset.distScale;
      if (minimal) {
        presetTheta = -Math.PI * 0.06;
        presetPhi = Math.PI * 0.24;
      }
      distance = Math.max(105, span * fitScale * narrowFactor);
      target = new THREE.Vector3(cx, matThick * 0.5, -cy);
    } else {
      const span = Math.max(xMax, yMax, 110);
      const isoScale = minimal ? 4.05 : preset.distScale;
      if (minimal && key === "iso") {
        presetTheta = -Math.PI * 0.19;
        presetPhi = Math.PI * 0.31;
      }
      distance = span * isoScale * narrowFactor;
      target = new THREE.Vector3(xMax * 0.5, key === "top" ? 0 : minimal ? 10 : 28, -yMax * 0.5);
    }
    const orb = orbitRef.current;
    // 最短路径转到目标方位角，避免绕远圈
    let theta = presetTheta;
    while (theta - orb.theta > Math.PI) theta -= Math.PI * 2;
    while (theta - orb.theta < -Math.PI) theta += Math.PI * 2;
    if (instant || !sceneRef.current) {
      orb.goal = null;
      orb.theta = theta;
      orb.phi = presetPhi;
      orb.distance = distance;
      orb.target.copy(target);
      applyCameraOrbit();
      return;
    }
    orb.goal = { theta, phi: presetPhi, distance, target };
    sceneRef.current?.requestRender?.();
  }, [xMax, yMax, matThick, minimal, mountRef, sceneRef, setActivePreset, getFocusBox, applyCameraOrbit]);

  // 拖拽旋转 / 平移，双指缩放（用 Pointer Capture 防止掠过浮层或离开视口边缘时断触）
  const handlePointerDown = (e) => {
    const orb = orbitRef.current;
    orb.goal = null;
    orb.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    orb.dragging = true;
    orb.panMode = e.button === 2 || e.shiftKey;
    orb.lastX = e.clientX;
    orb.lastY = e.clientY;
    try {
      e.currentTarget?.setPointerCapture?.(e.pointerId);
    } catch {
      // ignore synthetic events without active pointerId
    }
  };

  const handlePointerMove = (e) => {
    const orb = orbitRef.current;
    const touch = orb.pointers.get(e.pointerId);
    if (!orb.dragging || !touch) return;
    if (orb.pointers.size > 1) {
      const before = pointerSpread(orb.pointers);
      touch.x = e.clientX;
      touch.y = e.clientY;
      const after = pointerSpread(orb.pointers);
      if (before > 0 && after > 0) zoomOrbit(orb, before / after);
      applyCameraOrbit();
      return;
    }
    const dx = e.clientX - orb.lastX;
    const dy = e.clientY - orb.lastY;
    orb.lastX = e.clientX;
    orb.lastY = e.clientY;

    if (orb.panMode) {
      const panFactor = orb.distance * 0.0015;
      orb.target.x -= dx * panFactor;
      orb.target.z -= dy * panFactor;
    } else {
      orb.theta -= dx * 0.0065;
      orb.phi = Math.min(Math.PI * 0.48, Math.max(0.03, orb.phi - dy * 0.0065));
    }
    applyCameraOrbit();
  };

  const handlePointerUp = (e) => {
    const orb = orbitRef.current;
    if (!orb.pointers.delete(e.pointerId)) return;
    try {
      e.currentTarget?.releasePointerCapture?.(e.pointerId);
    } catch {
      // ignore already released capture
    }
    // 双指松开一指后，从剩下那根手指的位置接着旋转，画面不跳
    const [rest] = orb.pointers.values();
    orb.dragging = Boolean(rest);
    if (rest) {
      orb.lastX = rest.x;
      orb.lastY = rest.y;
    }
  };

  return {
    orbitRef,
    syncInspectAttributes,
    applyCameraOrbit,
    selectPreset,
    handlePointerDown,
    handlePointerMove,
    handlePointerUp,
  };
}
