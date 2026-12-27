// Three.js 数字孪生视口挂载、共享渲染器所有权、按需渲染循环、上下文丢失恢复与显存回收。
import * as THREE from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import { disposeObjectResources } from "./threeDispose.js";
import {
  MAX_PIXEL_RATIO,
  acquireTwinRenderer,
  applyGhost,
  bindContextLossRecovery,
  claimTwinStageOwner,
  makeGlowTexture,
  releaseCanvas,
  releaseTwinStageOwner,
} from "../../twin/stageVisuals.js";
import { applyStagePalette, paintFloorDisc, stagePalette } from "../../twin/stagePalette.js";
import { resolvePoseAtProgress } from "./twinState.js";

export function zoomOrbit(orb, factor) {
  orb.distance = Math.min(1800, Math.max(30, orb.distance * factor));
}

/** 前两个触点之间的距离。 */
export function pointerSpread(pointers) {
  const [a, b] = pointers.values();
  return Math.hypot(a.x - b.x, a.y - b.y);
}

/** 初始化 Three.js 场景、共享画布占用、按需渲染与事件监听；返回完整资源释放函数。 */
export function mountTwinStageScene({
  container,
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
  onWebglError,
}) {
  if (!container) return undefined;

  let renderer;
  try {
    renderer = acquireTwinRenderer();
  } catch (err) {
    onWebglError(err?.message || "当前环境不支持 WebGL 3D 渲染");
    return undefined;
  }

  const width = Math.max(320, container.clientWidth || 640);
  const height = Math.max(200, container.clientHeight || 420);
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, MAX_PIXEL_RATIO));
  renderer.setSize(width, height, false);
  // 透明清屏，背景交给 CSS 的影棚渐变；ACES 色调映射 + 软阴影
  renderer.setClearColor(0x000000, 0);
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.05;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  renderer.shadowMap.autoUpdate = false;
  renderer.shadowMap.needsUpdate = true;

  container.innerHTML = "";
  container.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  const initialFov = height < 520 ? Math.min(62, 38 * Math.pow(520 / height, 0.55)) : 38;
  const camera = new THREE.PerspectiveCamera(initialFov, width / height, 1, 5000);

  // 室内反射环境：让导轨、光轴、电机端盖等金属件有真实高光
  const pmrem = new THREE.PMREMGenerator(renderer);
  const roomEnvironment = new RoomEnvironment();
  const envTexture = pmrem.fromScene(roomEnvironment, 0.04).texture;
  // 只用来生成反射贴图，生成后立即释放它自己的几何体与材质
  roomEnvironment.dispose();
  scene.environment = envTexture;
  scene.environmentIntensity = 0.55;

  // 三点布光：半球环境光 + 投影主光 + 背后冷色轮廓光
  const hemiLight = new THREE.HemisphereLight(0xe8eefc, 0x1a1f2b, 0.75);
  hemiLight.position.set(0, 400, 0);
  scene.add(hemiLight);

  const keyLight = new THREE.DirectionalLight(0xfff4e6, 2.2);
  keyLight.position.set(170, 320, 200);
  keyLight.castShadow = true;
  keyLight.shadow.mapSize.set(1024, 1024);
  keyLight.shadow.camera.left = -190;
  keyLight.shadow.camera.right = 190;
  keyLight.shadow.camera.top = 190;
  keyLight.shadow.camera.bottom = -190;
  keyLight.shadow.camera.near = 40;
  keyLight.shadow.camera.far = 900;
  keyLight.shadow.bias = -0.0004;
  keyLight.shadow.normalBias = 0.6;
  keyLight.shadow.radius = 3;
  scene.add(keyLight);
  scene.add(keyLight.target);

  const rimLight = new THREE.DirectionalLight(0x9db4ff, 1.1);
  rimLight.position.set(-200, 200, -260);
  scene.add(rimLight);

  // 承托地面：只接收阴影的透明平面 + 柔和的圆形影棚地台
  const floorGroup = new THREE.Group();
  const shadowFloorMat = new THREE.ShadowMaterial({ color: 0x000000, opacity: 0.38 });
  const shadowFloor = new THREE.Mesh(
    new THREE.PlaneGeometry(1400, 1400).rotateX(-Math.PI / 2),
    shadowFloorMat,
  );
  shadowFloor.receiveShadow = true;
  floorGroup.add(shadowFloor);
  const floorDiscCanvas = document.createElement("canvas");
  floorDiscCanvas.width = 256;
  floorDiscCanvas.height = 256;
  paintFloorDisc(floorDiscCanvas, stagePalette(latestRef.current?.effectiveTheme || "dark"));
  const floorDiscTex = new THREE.CanvasTexture(floorDiscCanvas);
  floorDiscTex.colorSpace = THREE.SRGBColorSpace;
  const floorDisc = new THREE.Mesh(
    new THREE.PlaneGeometry(620, 620).rotateX(-Math.PI / 2),
    new THREE.MeshBasicMaterial({ map: floorDiscTex, transparent: true, depthWrite: false }),
  );
  floorDisc.position.y = 0.05;
  floorDisc.renderOrder = -1;
  floorGroup.add(floorDisc);
  floorGroup.position.y = -6.1;
  scene.add(floorGroup);

  // 场景分组
  const frameGroup = new THREE.Group();
  const enclosureGroup = new THREE.Group();
  const workpieceGroup = new THREE.Group();
  const toolpathGroup = new THREE.Group();
  const cursorGroup = new THREE.Group();
  const gantryGroup = new THREE.Group();
  const headGroup = new THREE.Group();
  gantryGroup.add(headGroup);

  scene.add(frameGroup);
  scene.add(enclosureGroup);
  scene.add(workpieceGroup);
  scene.add(toolpathGroup);
  scene.add(cursorGroup);
  scene.add(gantryGroup);

  // 激光束与落点：出光时为细亮的 450nm 蓝紫光束 + 加色辉光；不出光时只在板面留一个小定位环
  const beamCoreGeo = new THREE.CylinderGeometry(0.16, 0.08, 1, 12);
  const beamCoreMat = new THREE.MeshBasicMaterial({
    color: 0xe4dcff,
    transparent: true,
    opacity: 0.95,
    blending: THREE.AdditiveBlending,
    depthWrite: false,
  });
  const beamCoreMesh = new THREE.Mesh(beamCoreGeo, beamCoreMat);

  const beamHaloGeo = new THREE.CylinderGeometry(0.75, 0.32, 1, 16, 1, true);
  const beamHaloMat = new THREE.MeshBasicMaterial({
    color: 0x7c5cff,
    transparent: true,
    opacity: 0.35,
    blending: THREE.AdditiveBlending,
    depthWrite: false,
    side: THREE.DoubleSide,
  });
  const beamHaloMesh = new THREE.Mesh(beamHaloGeo, beamHaloMat);

  // 不出光时的定位环
  const spotRingGeo = new THREE.RingGeometry(1.6, 2.2, 40);
  spotRingGeo.rotateX(-Math.PI / 2);
  const spotRingMat = new THREE.MeshBasicMaterial({
    color: 0x7dd3fc,
    side: THREE.DoubleSide,
    transparent: true,
    opacity: 0.85,
    depthWrite: false,
  });
  const spotRingMesh = new THREE.Mesh(spotRingGeo, spotRingMat);

  const spotCenterGeo = new THREE.CircleGeometry(0.45, 20);
  spotCenterGeo.rotateX(-Math.PI / 2);
  const spotCenterMat = new THREE.MeshBasicMaterial({
    color: 0xffffff,
    side: THREE.DoubleSide,
    transparent: true,
    opacity: 0.95,
    depthWrite: false,
  });
  const spotCenterMesh = new THREE.Mesh(spotCenterGeo, spotCenterMat);

  // 出光落点辉光（始终朝向相机的加色贴图）
  const glowTexture = makeGlowTexture();
  const spotGlow = new THREE.Sprite(
    new THREE.SpriteMaterial({
      map: glowTexture,
      color: 0xffffff,
      transparent: true,
      blending: THREE.AdditiveBlending,
      depthWrite: false,
    }),
  );
  spotGlow.visible = false;

  const spotPointLight = new THREE.PointLight(0x8b7bff, 0, 70, 1.6);

  scene.add(beamCoreMesh);
  scene.add(beamHaloMesh);
  scene.add(spotRingMesh);
  scene.add(spotCenterMesh);
  scene.add(spotGlow);
  scene.add(spotPointLight);

  const ownerToken = Symbol("twin-stage");
  sceneRef.current = {
    renderer,
    scene,
    camera,
    hemiLight,
    keyLight,
    rimLight,
    shadowFloorMat,
    floorDiscCanvas,
    floorDiscTex,
    frameGroup,
    enclosureGroup,
    workpieceGroup,
    toolpathGroup,
    cursorGroup,
    gantryGroup,
    headGroup,
    beamCoreMesh,
    beamHaloMesh,
    spotRingMesh,
    spotCenterMesh,
    spotGlow,
    spotPointLight,
    laserOn: false,
    powerRatio: 0,
    theme: latestRef.current?.effectiveTheme || "dark",
    palette: stagePalette(latestRef.current?.effectiveTheme || "dark"),
    minimal: Boolean(latestRef.current?.minimal),
    ownsCanvas: true,
    burn: null,
    cutVertexPrefix: null,
    ghostMats: null,
    ghostLevel: 0,
    ghostTarget: 0,
    rasterMesh: null,
    vectorCutLine: null,
    useCanvasBurnForVector: false,
    doneCutLine: null,
    todoCutLine: null,
    rapidLine: null,
    arrowLine: null,
    envelopeLine: null,
    workAreaMat: null,
    cometLine: null,
    cursorXLine: null,
    cursorYLine: null,
    headLedMat: null,
    fanHubMesh: null,
    shadowDirty: true,
    lastShadowHeadX: NaN,
    lastShadowHeadY: NaN,
    animId: 0,
    onBurnBaseUpdated: () => {
      const c = sceneRef.current;
      if (!c) return;
      const pb = playbackRef.current;
      const p = pb?.active
        ? resolvePoseAtProgress(toolpathRef.current, pb.progressRef?.current ?? 0)
        : poseRef.current;
      applyPoseToSceneRef.current?.(c, p);
    },
  };
  applyStagePalette(sceneRef.current, latestRef.current?.effectiveTheme || "dark", {
    brightMode: latestRef.current?.minimal ? true : latestRef.current?.brightMode ?? true,
  });

  // 按需渲染 + 60fps Ref 驱动零 React 重渲染离线推演：
  // - 推演播放时在单条 rAF 内直接更新 Three.js 位姿与 GPU Shader Uniform（60 fps），仅 5 Hz 同步 React 进度条/读数；
  // - 暂停/播完且无相机过渡/护罩淡入淡出时立即停帧（0 clear 空载）。
  let pulsePhase = 0;
  let lastSimTime = 0;
  let lastHudSyncAt = 0;
  const renderFrame = (now = performance.now()) => {
    const ctx = sceneRef.current;
    if (!ctx || !ctx.ownsCanvas) {
      if (ctx) ctx.animId = 0;
      return;
    }
    let animating = false;
    const pb = playbackRef.current;
    const advancingPlayback = Boolean(pb?.active && !document.hidden);
    if (advancingPlayback) {
      pulsePhase += 0.12;
    }

    if (advancingPlayback) {
      const tp = toolpathRef.current;
      const totalDur = Math.max(0.05, Number(tp?.estimatedSeconds) || 0.05);
      const dt = lastSimTime > 0 ? Math.min(0.1, Math.max(0, (now - lastSimTime) / 1000)) : 0;
      lastSimTime = now;
      let nextProgress = (pb.progressRef?.current ?? 0) + dt / totalDur;
      let finished = false;
      if (nextProgress >= 1) {
        if (pb.loop) {
          nextProgress = 0;
        } else {
          nextProgress = 1;
          finished = true;
        }
      }
      if (pb.progressRef) pb.progressRef.current = nextProgress;
      const livePose = resolvePoseAtProgress(tp, nextProgress);
      applyPoseToSceneRef.current?.(ctx, livePose);
      if (finished) {
        lastHudSyncAt = now;
        pb.onProgressSync?.(1);
        pb.onFinished?.();
      } else {
        if (now - lastHudSyncAt >= 200) {
          lastHudSyncAt = now;
          pb.onProgressSync?.(nextProgress);
        }
        animating = true;
      }
    } else {
      lastSimTime = 0;
    }

    // 视角切换平滑过渡
    const orb = orbitRef.current;
    if (orb.goal && !orb.dragging) {
      const k = 0.14;
      orb.theta += (orb.goal.theta - orb.theta) * k;
      orb.phi += (orb.goal.phi - orb.phi) * k;
      orb.distance += (orb.goal.distance - orb.distance) * k;
      orb.target.lerp(orb.goal.target, k);
      if (
        Math.abs(orb.goal.theta - orb.theta) < 1e-3 &&
        Math.abs(orb.goal.phi - orb.phi) < 1e-3 &&
        Math.abs(orb.goal.distance - orb.distance) < 0.05 &&
        orb.target.distanceTo(orb.goal.target) < 0.05
      ) {
        orb.theta = orb.goal.theta;
        orb.phi = orb.goal.phi;
        orb.distance = orb.goal.distance;
        orb.target.copy(orb.goal.target);
        orb.goal = null;
      }
      applyCameraOrbit();
      animating = animating || Boolean(orb.goal);
    }
    if (ctx.laserOn) {
      // 出光时落点辉光轻微闪烁、散热风扇转动：仅在推演推进时逐帧变化，暂停时保持完全静止
      const flicker = advancingPlayback
        ? 1 + Math.sin(pulsePhase * 2.7) * 0.08 + Math.sin(pulsePhase * 6.1) * 0.05
        : 1;
      const artCloseup = Boolean(ctx.minimal && ctx.ghostLevel > 0.55);
      const size = (artCloseup ? 2.4 + ctx.powerRatio * 2.0 : 5 + ctx.powerRatio * 6) * flicker;
      ctx.spotGlow.scale.set(size, size, 1);
      if (advancingPlayback && ctx.fanHubMesh) ctx.fanHubMesh.rotation.z += 0.18;
    }
    if (ctx.ghostMats && ctx.ghostLevel !== ctx.ghostTarget) {
      ctx.ghostLevel += (ctx.ghostTarget - ctx.ghostLevel) * 0.15;
      if (Math.abs(ctx.ghostTarget - ctx.ghostLevel) < 0.01) ctx.ghostLevel = ctx.ghostTarget;
      applyGhost(ctx, ctx.ghostLevel);
      ctx.shadowDirty = true;
      animating = animating || ctx.ghostLevel !== ctx.ghostTarget;
    }
    if (ctx.shadowDirty) {
      ctx.renderer.shadowMap.needsUpdate = true;
      ctx.shadowDirty = false;
    }
    ctx.renderer.render(ctx.scene, ctx.camera);
    ctx.animId = animating ? requestAnimationFrame(renderFrame) : 0;
  };
  sceneRef.current.requestRender = () => {
    const ctx = sceneRef.current;
    if (ctx && ctx.ownsCanvas && !ctx.animId) ctx.animId = requestAnimationFrame(renderFrame);
  };
  // 互斥占用共享 WebGL 画布：旧 /twin 页与新 TwinSheet 并存时由后挂载者接管，关闭后自动归还
  claimTwinStageOwner(ownerToken, {
    onDisplaced: () => {
      const ctx = sceneRef.current;
      if (!ctx) return;
      ctx.ownsCanvas = false;
      if (ctx.animId) {
        cancelAnimationFrame(ctx.animId);
        ctx.animId = 0;
      }
    },
    onReclaim: () => {
      const ctx = sceneRef.current;
      const host = mountRef.current;
      if (!ctx || !host) return;
      ctx.ownsCanvas = true;
      host.innerHTML = "";
      host.appendChild(renderer.domElement);
      ctx.shadowDirty = true;
      syncStageViewport();
      ctx.requestRender?.();
    },
  });
  // 立即按当前预设落位相机，兼容 React.StrictMode 双次挂载（新建 camera 默认在原点）
  latestRef.current?.selectPreset?.(latestRef.current.activePreset, { instant: true });
  cameraPlacedRef.current = true;
  renderFrame();

  const handleVisibility = () => {
    if (!document.hidden && playbackRef.current?.active) {
      lastSimTime = 0;
      sceneRef.current?.requestRender?.();
    }
  };
  document.addEventListener("visibilitychange", handleVisibility);
  // GPU 重置后按需渲染不会自己重画：恢复时标脏阴影并请求一帧
  const unbindContextLoss = bindContextLossRecovery(renderer.domElement, {
    onRestored: () => {
      const ctx = sceneRef.current;
      if (!ctx) return;
      ctx.shadowDirty = true;
      ctx.requestRender?.();
    },
  });

  const handleResize = () => {
    syncStageViewport();
  };
  // 原生非 passive 滚轮监听：React 合成 onWheel 在浏览器里默认为 passive，preventDefault 拦不住整页跟着滚
  const handleNativeWheel = (e) => {
    e.preventDefault();
    const orb = orbitRef.current;
    orb.goal = null;
    zoomOrbit(orb, e.deltaY > 0 ? 1.09 : 0.91);
    applyCameraOrbit();
  };
  const resizeObserver = typeof ResizeObserver !== "undefined" ? new ResizeObserver(handleResize) : null;
  resizeObserver?.observe(container);
  container.addEventListener("wheel", handleNativeWheel, { passive: false });
  window.addEventListener("resize", handleResize);

  return () => {
    document.removeEventListener("visibilitychange", handleVisibility);
    unbindContextLoss();
    window.removeEventListener("resize", handleResize);
    container.removeEventListener("wheel", handleNativeWheel);
    resizeObserver?.disconnect();
    if (sceneRef.current?.animId) {
      cancelAnimationFrame(sceneRef.current.animId);
    }
    // 卸载时释放全部几何体 / 材质 / 贴图与阴影贴图；渲染器（WebGL 上下文）摘下画布留给下次复用
    const ctx = sceneRef.current;
    const hadCanvas = Boolean(ctx?.ownsCanvas);
    disposeObjectResources(scene);
    // 阴影贴图（2048² 渲染目标）不在材质上，要单独释放
    scene.traverse((object) => object.shadow?.dispose?.());
    envTexture.dispose();
    pmrem.dispose();
    releaseCanvas(ctx?.burn?.canvas);
    releaseCanvas(ctx?.burn?.base);
    releaseCanvas(floorDiscCanvas);
    releaseCanvas(glowTexture?.image);
    renderer.renderLists.dispose();
    if (hadCanvas) {
      renderer.domElement?.remove?.();
    }
    sceneRef.current = null;
    cameraPlacedRef.current = false;
    releaseTwinStageOwner(ownerToken);
  };
}
