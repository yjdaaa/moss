import React, { useEffect, useRef, useState, useCallback } from "react";
import { materialLook } from "../../materials/materialLook.js";
import {
  DEFAULT_PRESET,
  GHOST_PRESETS,
  applyCoverVisibility,
  placeOffsetObjects,
} from "../../twin/stageVisuals.js";
import { applyStagePalette } from "../../twin/stagePalette.js";
import { rebuildMachineScene } from "../../twin/buildMachineScene.js";
import { rebuildToolpathLines } from "../../twin/buildToolpathLines.js";
import { isDirectHardwarePose } from "./twinState.js";
import { applyPoseToTwinScene } from "./twinStagePoseSync.js";
import { mountTwinStageScene } from "./twinStageScene.js";
import { useTwinStageOrbit } from "./useTwinStageOrbit.js";
import { TwinStageFallback2D } from "./TwinStageFallback2D.jsx";
import { TwinStageHudBottom, TwinStageHudTop, TwinStageViewRail } from "./TwinStageHud.jsx";

/**
 * 大鱼 DIY 翼宿 V1.0 (Yisu V1.0) 真实三维数字孪生视口
 * 严格依据《翼宿 V1.0 图纸包》全套 STEP 打印件与 DXF 亚克力图纸建模：
 * - 有效可调雕刻工作区：默认 100 × 100 mm（原点 (0,0) 位于工作区左前角）
 * - 底板.STEP (193×222×6mm) + 切割垫板.STEP (121.9×121.9×4.5mm)
 * - 侧框_左/右.STEP + 背板.STEP + 顶盖框架.STEP + 主板盖.STEP + 4028 排烟风扇
 * - 顶部观察板_厚度3mm.DXF (186.8×213mm) + 前遮光板_厚度3mm.DXF (158×107mm) 半透防激光亚克力
 * - 3 根 140mm MGN9H 线性导轨 + 2 台 42 步进电机 (40mm) + Ø8×186mm 联动光轴 + 前置惰轮调节块与手拧螺帽
 * - 激光头打印件总成：X轴连接件.STEP + 激光头转接板_5W.STEP + 同步带卡齿.STEP + 线束固定器.STEP + 24V 5W 激光器
 */
function viewToPreset(view) {
  if (view === "art") return "fit";
  if (view === "machine") return "iso";
  return DEFAULT_PRESET;
}

export function TwinStage3D({
  workspace,
  toolpath,
  pose,
  playback = null,
  showZAxis = false,
  showRapid = true,
  followHead = false,
  onToggleRapid,
  onToggleFollow,
  minimal = false,
  view = null,
  theme = "dark",
}) {
  const stageWrapRef = useRef(null);
  const mountRef = useRef(null);
  const sceneRef = useRef(null);
  const initialPreset = view ? viewToPreset(view) : DEFAULT_PRESET;
  const effectiveTheme = theme === "light" ? "light" : "dark";
  const [webglError, setWebglError] = useState("");
  const [activePreset, setActivePreset] = useState(initialPreset);
  const [brightMode, setBrightMode] = useState(true);
  const [showEnclosure, setShowEnclosure] = useState(false);
  const [hudCollapsed, setHudCollapsed] = useState(() => {
    if (minimal) return true;
    try {
      const saved = window.localStorage.getItem("moss_yisu_hud_collapsed_v1");
      if (saved === "1" || saved === "true") return true;
      if (saved === "0" || saved === "false") return false;
    } catch {
      // ignore storage errors
    }
    return false;
  });
  const [stageHeight, setStageHeight] = useState(() => {
    if (minimal) return null;
    try {
      const raw = window.localStorage.getItem("moss_yisu_stage_height_v1");
      if (raw !== null && raw !== "") {
        const saved = Number(raw);
        if (Number.isFinite(saved) && saved >= 220 && saved <= 960) {
          return Math.round(saved);
        }
      }
    } catch {
      // ignore storage errors
    }
    return null;
  });
  const [resizingStage, setResizingStage] = useState(false);

  const syncStageViewport = useCallback((explicitHeight) => {
    const ctx = sceneRef.current;
    const container = mountRef.current;
    if (!ctx || !container || !ctx.ownsCanvas) return;
    if (!minimal && Number.isFinite(explicitHeight) && stageWrapRef.current) {
      stageWrapRef.current.style.height = `${explicitHeight}px`;
    }
    const w = Math.max(240, container.clientWidth || 640);
    const h = Math.max(180, Number.isFinite(explicitHeight) ? explicitHeight : container.clientHeight || 420);
    ctx.camera.aspect = w / h;
    // 往上拉缩小时对垂直视场角做平滑补偿，防止高度变小导致 3D 机台被线性压扁缩得过小
    ctx.camera.fov = h < 520 ? Math.min(62, 38 * Math.pow(520 / h, 0.55)) : 38;
    ctx.camera.updateProjectionMatrix();
    ctx.renderer.setSize(w, h, false);
    ctx.renderer.render(ctx.scene, ctx.camera);
  }, [minimal]);

  const updateStageHeight = useCallback((nextH) => {
    if (nextH === null) {
      setStageHeight(null);
      if (stageWrapRef.current) {
        stageWrapRef.current.style.height = "";
      }
      try {
        window.localStorage.removeItem("moss_yisu_stage_height_v1");
      } catch {
        // ignore storage errors
      }
      requestAnimationFrame(() => syncStageViewport());
      return;
    }
    const clamped = Math.min(960, Math.max(220, Math.round(Number(nextH) || 520)));
    setStageHeight(clamped);
    syncStageViewport(clamped);
    try {
      window.localStorage.setItem("moss_yisu_stage_height_v1", String(clamped));
    } catch {
      // ignore storage errors
    }
  }, [syncStageViewport]);

  const stageResizeCleanupRef = useRef(null);
  useEffect(() => () => {
    stageResizeCleanupRef.current?.();
  }, []);

  const handleStageResizeStart = useCallback((e) => {
    e.preventDefault();
    e.stopPropagation();
    stageResizeCleanupRef.current?.();
    const startY = e.clientY;
    const startH = stageHeight ?? stageWrapRef.current?.clientHeight ?? 520;
    setResizingStage(true);

    const onMove = (moveEvent) => {
      const dy = moveEvent.clientY - startY;
      updateStageHeight(startH + dy);
    };
    const cleanup = () => {
      setResizingStage(false);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", cleanup);
      window.removeEventListener("pointercancel", cleanup);
      if (stageResizeCleanupRef.current === cleanup) {
        stageResizeCleanupRef.current = null;
      }
    };
    stageResizeCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", cleanup);
    window.addEventListener("pointercancel", cleanup);
  }, [stageHeight, updateStageHeight]);

  const toggleHudCollapsed = useCallback(() => {
    setHudCollapsed((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem("moss_yisu_hud_collapsed_v1", next ? "1" : "0");
      } catch {
        // ignore storage errors
      }
      return next;
    });
  }, []);

  const xMax = workspace?.xTravelMm || 100;
  const yMax = workspace?.yTravelMm || 100;
  const zMax = workspace?.zTravelMm || 20;
  const matWidth = workspace?.material?.widthMm || xMax;
  const matHeight = workspace?.material?.heightMm || yMax;
  const matThick = workspace?.material?.thicknessMm || 3;
  const matName = workspace?.material?.name || "椴木板";
  const offsetX = Number(workspace?.offsetX ?? workspace?.material?.offsetX) || 0;
  const offsetY = Number(workspace?.offsetY ?? workspace?.material?.offsetY) || 0;
  const textOffsetX = Number(workspace?.textOffsetX ?? workspace?.material?.textOffsetX) || 0;
  const textOffsetY = Number(workspace?.textOffsetY ?? workspace?.material?.textOffsetY) || 0;
  const toolpathOffsetX = Number(workspace?.toolpathOffsetX ?? (offsetX + textOffsetX)) || 0;
  const toolpathOffsetY = Number(workspace?.toolpathOffsetY ?? (offsetY + textOffsetY)) || 0;
  const toolpathScaleX = Number(workspace?.toolpathScaleX ?? workspace?.material?.toolpathScaleX) || 1;
  const toolpathScaleY = Number(workspace?.toolpathScaleY ?? workspace?.material?.toolpathScaleY) || 1;

  const latestRef = useRef(null);
  const playbackRef = useRef(playback);
  const toolpathRef = useRef(toolpath);
  const poseRef = useRef(pose);
  const applyPoseToSceneRef = useRef(null);
  const sceneBuildCountRef = useRef(0);
  const cameraPlacedRef = useRef(false);

  const {
    orbitRef,
    syncInspectAttributes,
    applyCameraOrbit,
    selectPreset,
    handlePointerDown,
    handlePointerMove,
    handlePointerUp,
  } = useTwinStageOrbit({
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
  });

  // 场景初始化的第一帧就要读到取景参数，否则相机会留在机台原点。
  useEffect(() => {
    latestRef.current = {
      selectPreset,
      activePreset,
      offsetX,
      offsetY,
      matWidth,
      matHeight,
      toolpathOffsetX,
      toolpathOffsetY,
      toolpathScaleX,
      toolpathScaleY,
      xMax,
      yMax,
      matThick,
      followHead,
      showRapid,
      minimal,
      effectiveTheme,
      brightMode,
      syncInspectAttributes,
    };
    playbackRef.current = playback;
    toolpathRef.current = toolpath;
    poseRef.current = pose;
  });

  // 初始化 Three.js 场景与渲染循环
  useEffect(() => mountTwinStageScene({
    container: mountRef.current,
    mountRef,
    latestRef,
    playbackRef,
    toolpathRef,
    poseRef,
    orbitRef,
    sceneRef,
    cameraPlacedRef,
    applyPoseToSceneRef,
    applyCameraOrbit,
    syncStageViewport,
    onWebglError: setWebglError,
  }), [applyCameraOrbit, syncStageViewport, orbitRef]);

  // 深浅主题与灯光切换：仅原地改材质颜色、灯光强度、地台与着色器颜色，绝不重建场景（保留视角与播放进度）
  useEffect(() => {
    const ctx = sceneRef.current;
    if (!ctx) return;
    applyStagePalette(ctx, effectiveTheme, { brightMode: minimal ? true : brightMode });
  }, [effectiveTheme, brightMode, minimal]);

  // 外部受控视角切换（"machine" | "art"）
  const prevControlledViewRef = useRef(view);
  useEffect(() => {
    if (!view || view === prevControlledViewRef.current) return;
    prevControlledViewRef.current = view;
    selectPreset(viewToPreset(view));
  }, [view, selectPreset]);

  // 切换半透亚克力护罩（顶盖、前遮光板、上侧框、铰链与卡扣）显隐；背板、风扇、主板盖等实体件始终显示。
  // 默认隐藏护罩（2026-11-07）：橙色亚克力会把整台机器染成褐色并挡住板面
  const ghostTargetRef = useRef(GHOST_PRESETS.has(activePreset) ? 1 : 0);
  useEffect(() => {
    ghostTargetRef.current = GHOST_PRESETS.has(activePreset) ? 1 : 0;
    if (sceneRef.current) {
      sceneRef.current.ghostTarget = ghostTargetRef.current;
      sceneRef.current.requestRender?.();
    }
  }, [activePreset]);

  const showEnclosureRef = useRef(showEnclosure);
  useEffect(() => {
    showEnclosureRef.current = showEnclosure;
    applyCoverVisibility(sceneRef.current, showEnclosure);
    if (sceneRef.current) sceneRef.current.shadowDirty = true;
    sceneRef.current?.requestRender?.();
  }, [showEnclosure]);

  // 播放状态切为激活时立即启动 60fps 渲染循环；暂停时停帧并把当前进度精确落位
  const playbackActive = Boolean(playback?.active);
  useEffect(() => {
    if (playbackActive) {
      sceneRef.current?.requestRender?.();
    }
  }, [playbackActive, toolpath]);

  // 当切换/上传新刀路时，若处于 fit 视角则自动对焦到刀路区域（调整材料坐标时保持机台视角稳定，直观看到材料与激光头在台面上移动）
  useEffect(() => {
    if (!cameraPlacedRef.current) {
      // 首次挂载直接摆到默认视角，不做过渡
      cameraPlacedRef.current = Boolean(sceneRef.current);
      latestRef.current.selectPreset(latestRef.current.activePreset, { instant: true });
    } else if (latestRef.current.activePreset === "fit") {
      latestRef.current.selectPreset("fit");
    }
  }, [toolpath]);

  // 按《B站【大鱼DIY】激光雕刻机_翼宿 V1.0 图纸包》构建真实机台、导轨、电机、外壳与激光头打印件总成
  useEffect(() => {
    sceneBuildCountRef.current += 1;
    rebuildMachineScene(sceneRef.current, {
      xMax,
      yMax,
      zMax,
      matWidth,
      matHeight,
      matThick,
      matName,
      materialLook: materialLook(matName),
      minimal: Boolean(latestRef.current?.minimal),
      showEnclosure: showEnclosureRef.current,
      ghostTarget: ghostTargetRef.current,
      offsets: latestRef.current,
    });
    latestRef.current?.syncInspectAttributes?.();
    sceneRef.current?.requestRender?.();
    // 偏置不在依赖里：只改板材 / 雕刻起点时由下一个 effect 平移对象，不重建机台；主题不在依赖里：切主题只改颜色
  }, [xMax, yMax, zMax, matWidth, matHeight, matThick, matName]);

  // 板材起点与雕刻起点变化：只平移相关对象（2026-11-05）
  useEffect(() => {
    placeOffsetObjects(sceneRef.current, { offsetX, offsetY, toolpathOffsetX, toolpathOffsetY, matWidth, matHeight, matThick });
    if (sceneRef.current) sceneRef.current.shadowDirty = true;
    syncInspectAttributes();
    sceneRef.current?.requestRender?.();
  }, [offsetX, offsetY, toolpathOffsetX, toolpathOffsetY, matWidth, matHeight, matThick, syncInspectAttributes]);

  // 构建三维刀路轨迹：光栅走 2 三角形 GPU 掩码 Shader，矢量走单缓冲 Shader
  useEffect(() => {
    rebuildToolpathLines(sceneRef.current, {
      toolpath,
      matThick,
      matName,
      materialLook: materialLook(matName),
      minimal: Boolean(latestRef.current?.minimal),
      showRapid: latestRef.current.showRapid,
    });
    syncInspectAttributes();
    sceneRef.current?.requestRender?.();
  }, [toolpath, matThick, matName, syncInspectAttributes]);

  // 同步 G0 空移线与方向箭头显隐
  useEffect(() => {
    const ctx = sceneRef.current;
    if (ctx?.rapidLine) ctx.rapidLine.visible = Boolean(showRapid);
    if (ctx?.arrowLine) ctx.arrowLine.visible = Boolean(showRapid);
    ctx?.requestRender?.();
  }, [showRapid]);

  const applyPoseToScene = useCallback((ctx, targetPose) => {
    const p = latestRef.current || {};
    applyPoseToTwinScene(ctx, targetPose, {
      toolpath: toolpathRef.current,
      state: {
        xMax: p.xMax ?? xMax,
        yMax: p.yMax ?? yMax,
        matThick: p.matThick ?? matThick,
        offsetX: p.offsetX ?? offsetX,
        offsetY: p.offsetY ?? offsetY,
        toolpathOffsetX: p.toolpathOffsetX ?? toolpathOffsetX,
        toolpathOffsetY: p.toolpathOffsetY ?? toolpathOffsetY,
        toolpathScaleX: p.toolpathScaleX ?? toolpathScaleX,
        toolpathScaleY: p.toolpathScaleY ?? toolpathScaleY,
        followHead: p.followHead ?? followHead,
      },
      orbit: orbitRef.current,
      applyCameraOrbit,
      syncInspectAttributes,
    });
  }, [xMax, yMax, matThick, offsetX, offsetY, toolpathOffsetX, toolpathOffsetY, toolpathScaleX, toolpathScaleY, followHead, orbitRef, applyCameraOrbit, syncInspectAttributes]);

  useEffect(() => {
    applyPoseToSceneRef.current = applyPoseToScene;
  }, [applyPoseToScene]);

  // 非连续推演态（暂停、拖拽进度条、单步、下发同步、实机遥测）或几何参数变更时即时同步位姿并排一帧
  useEffect(() => {
    const ctx = sceneRef.current;
    if (!ctx) return;
    if (playbackRef.current?.active) return;
    applyPoseToScene(ctx, pose);
    ctx.requestRender?.();
  }, [pose, toolpath, xMax, yMax, matWidth, matHeight, matThick, matName, offsetX, offsetY, toolpathOffsetX, toolpathOffsetY, toolpathScaleX, toolpathScaleY, followHead, applyPoseToScene]);

  const isDirectHardwareCoord = isDirectHardwarePose(pose);
  const readoutX = isDirectHardwareCoord
    ? Number(pose?.x ?? 0)
    : Number(pose?.x ?? 0) * toolpathScaleX + toolpathOffsetX;
  const readoutY = isDirectHardwareCoord
    ? Number(pose?.y ?? 0)
    : Number(pose?.y ?? 0) * toolpathScaleY + toolpathOffsetY;
  const showReadoutZ = showZAxis || Math.abs(Number(pose?.z) || 0) > 1e-4;

  return (
    <div
      ref={stageWrapRef}
      data-testid={minimal ? "twin-stage-3d" : undefined}
      data-theme={effectiveTheme}
      data-view={activePreset === "fit" ? "art" : "machine"}
      data-webgl-fallback={webglError ? "true" : "false"}
      className={
        minimal
          ? "m-twin-canvas-wrap"
          : `m-twin-stage-wrap${brightMode ? " is-bright" : ""}${resizingStage ? " is-resizing" : ""}`
      }
      style={!minimal && stageHeight !== null ? { height: `${stageHeight}px` } : undefined}
    >
      {/* 视口浮层（仅检查模式展示；简洁模式 minimal 彻底隐藏） */}
      {!minimal && (
        <TwinStageHudTop
          hudCollapsed={hudCollapsed}
          toggleHudCollapsed={toggleHudCollapsed}
          isDirectHardwareCoord={isDirectHardwareCoord}
          pose={pose}
          readoutX={readoutX}
          readoutY={readoutY}
          showReadoutZ={showReadoutZ}
        />
      )}

      {!minimal && !hudCollapsed && (
        <TwinStageViewRail
          activePreset={activePreset}
          selectPreset={selectPreset}
          showEnclosure={showEnclosure}
          onToggleEnclosure={() => setShowEnclosure((v) => !v)}
          followHead={followHead}
          onToggleFollow={onToggleFollow}
          showRapid={showRapid}
          onToggleRapid={onToggleRapid}
          brightMode={brightMode}
          onToggleBrightMode={() => setBrightMode((v) => !v)}
          toggleHudCollapsed={toggleHudCollapsed}
        />
      )}

      {/* Three.js WebGL 渲染画布（若环境无 WebGL 则展示 2D 平面降级视图） */}
      {webglError ? (
        <TwinStageFallback2D
          toolpath={toolpath}
          pose={pose}
          playbackActive={playbackActive}
          playbackRef={playbackRef}
          toolpathRef={toolpathRef}
          effectiveTheme={effectiveTheme}
          minimal={minimal}
          xMax={xMax}
          yMax={yMax}
          offsetX={offsetX}
          offsetY={offsetY}
          matWidth={matWidth}
          matHeight={matHeight}
          toolpathOffsetX={toolpathOffsetX}
          toolpathOffsetY={toolpathOffsetY}
          toolpathScaleX={toolpathScaleX}
          toolpathScaleY={toolpathScaleY}
        />
      ) : (
        <div
          ref={mountRef}
          className="m-twin-webgl-canvas"
          title={minimal ? "拖动旋转 · 滚轮或双指缩放" : "左键拖动旋转 · 右键或 Shift 拖动平移 · 滚轮缩放"}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
          onContextMenu={(e) => e.preventDefault()}
        />
      )}

      {/* 底部图例与机台规格（仅检查模式显示） */}
      {!minimal && !hudCollapsed && (
        <TwinStageHudBottom
          hasHardwareLimits={Boolean(workspace?.hasHardwareLimits)}
          xMax={xMax}
          yMax={yMax}
          matName={matName}
          matWidth={matWidth}
          matHeight={matHeight}
          matThick={matThick}
        />
      )}

      {/* 3D 工作台底部可上下拖拽调节高度边框手柄（仅检查模式显示） */}
      {!minimal && (
        <div
          className="m-twin-stage-resize-handle"
          role="separator"
          aria-orientation="horizontal"
          aria-label="上下拖动边框放大或缩小 3D 工作台高度"
          title="按住底部边框上下拖动可放大或缩小 3D 工作台（双击恢复自适应高度）"
          onPointerDown={handleStageResizeStart}
          onDoubleClick={() => updateStageHeight(null)}
        >
          <span className="m-twin-stage-resize-grip" />
        </div>
      )}
    </div>
  );
}
