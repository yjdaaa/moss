import * as THREE from "three";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";
import { materialKind } from "../materials/materialKind.js";

// 视角预设（2026-11-07 视口改版）：默认“整机”斜 45° 看全机；切换时相机平滑过渡
export const CAMERA_PRESETS = {
  iso: { label: "整机", title: "整机 3D 视角", theta: -Math.PI * 0.2, phi: Math.PI * 0.32, distScale: 3.5 },
  fit: { label: "刀路", title: "聚焦刀路与板材", theta: Math.PI * 0.12, phi: Math.PI * 0.2, distScale: 2.3 },
  top: { label: "俯视", title: "俯视 XY", theta: 0, phi: 0.015, distScale: 2.7 },
  front: { label: "前视", title: "前视 XZ", theta: 0, phi: Math.PI * 0.44, distScale: 2.6 },
  side: { label: "侧视", title: "侧视 YZ", theta: -Math.PI * 0.5, phi: Math.PI * 0.4, distScale: 2.6 },
};
export const DEFAULT_PRESET = "iso";

// 与 src/materials/materialLook.js 保持同一套 10 种材料刻痕与侧面色口径（不静态导入 .webp，兼容 Node 单测）
const MATERIAL_LOOK_FALLBACK = {
  basswood: { ink: "#4a2a10", blend: "multiply", sideHex: 0xd9bc8c },
  walnut: { ink: "#24130a", blend: "multiply", sideHex: 0x6b472d },
  bamboo: { ink: "#4a2a10", blend: "multiply", sideHex: 0xcfb47e },
  cherry: { ink: "#3f1d0c", blend: "multiply", sideHex: 0xb16f45 },
  cork: { ink: "#2f190c", blend: "multiply", sideHex: 0xbc9163 },
  cardboard: { ink: "#4a2f17", blend: "multiply", sideHex: 0xb38e60 },
  leather: { ink: "#291206", blend: "multiply", sideHex: 0x8a5430 },
  acrylic: { ink: "#ffffff", blend: "normal", sideHex: 0xcbdbe6 },
  anodized: { ink: "#e4e8ee", blend: "normal", sideHex: 0x353942 },
  steel: { ink: "#2b2e33", blend: "multiply", sideHex: 0x9aa2ad },
};

function parseHexToRgb(hex, fallback = [74, 42, 16]) {
  const m = /^#?([0-9a-f]{6})$/i.exec(String(hex || "").trim());
  if (!m) return fallback;
  const n = Number.parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** 圆角盒体：打印件、电机与板材统一用小圆角，靠光照表现体积，避免“线框积木”观感。 */
export function rbox(w, h, d, r = 1.2) {
  const radius = Math.max(0.01, Math.min(r, Math.min(w, h, d) * 0.45));
  return new RoundedBoxGeometry(w, h, d, 3, radius);
}

/** 材料烧灼颜色与叠色方式：优先取 materials/materialLook.js 的真实 ink 与 blend。 */
export function burnStyleFor(name = "", look = null) {
  const kind = look?.kind || materialKind(name);
  const preset = MATERIAL_LOOK_FALLBACK[kind] || MATERIAL_LOOK_FALLBACK.basswood;
  const ink = look?.ink || preset.ink;
  const blend = look?.blend || preset.blend;
  const [r, g, b] = parseHexToRgb(ink);
  const isLightMark = blend === "normal";
  return {
    kind,
    ink,
    blend,
    rgb: `${r}, ${g}, ${b}`,
    vec: [r / 255, g / 255, b / 255],
    base: isLightMark ? 0.62 : 0.72,
    gain: isLightMark ? 0.36 : 0.26,
  };
}

/** 按 cover 方式将已加载的材质底图铺满目标画布，保持真实纹理纵横比不变形。 */
export function drawImageCover(g2d, img, width, height) {
  if (!g2d || !img) return false;
  const iw = img.naturalWidth || img.width || 0;
  const ih = img.naturalHeight || img.height || 0;
  if (!(iw > 0 && ih > 0 && width > 0 && height > 0)) return false;
  const scale = Math.max(width / iw, height / ih);
  const sw = width / scale;
  const sh = height / scale;
  const sx = (iw - sw) / 2;
  const sy = (ih - sh) / 2;
  g2d.drawImage(img, sx, sy, sw, sh, 0, 0, width, height);
  return true;
}

// 已加载的材质底图内存缓存（同一材质第二次打开同步直绘，不闪烁）
const materialImageCache = new Map();

/**
 * 加载本地 Vite 打包的真实材质底图（零网络请求）：
 * - 已缓存直接同步回调并返回 true；
 * - 首次加载走浏览器 Image 解码，完成后触发 onReady；
 * - SSR / Node 测试环境无 Image 时安全返回 false，由底色纹理兜底。
 */
export function loadMaterialTextureImage(url, onReady) {
  if (!url || typeof url !== "string" || typeof Image === "undefined") return false;
  const cached = materialImageCache.get(url);
  if (cached?.status === "loaded" && cached.img) {
    onReady?.(cached.img);
    return true;
  }
  if (cached?.status === "error") return false;
  if (cached?.status === "loading") {
    if (onReady) cached.waiters.push(onReady);
    return false;
  }
  const entry = { status: "loading", img: null, waiters: onReady ? [onReady] : [] };
  materialImageCache.set(url, entry);
  const img = new Image();
  img.decoding = "async";
  img.onload = () => {
    entry.status = "loaded";
    entry.img = img;
    const waiters = entry.waiters.splice(0);
    for (const cb of waiters) cb(img);
  };
  img.onerror = () => {
    entry.status = "error";
    entry.waiters.length = 0;
  };
  img.src = url;
  return false;
}

/** 生成板材表面底纹兜底（图片解码前或无 DOM Image 环境下显示）。 */
export function paintMaterialBase(g2d, width, height, name, colorHex) {
  const base = new THREE.Color(colorHex);
  g2d.fillStyle = `#${base.getHexString()}`;
  g2d.fillRect(0, 0, width, height);
  const kind = materialKind(name);
  const isWood = kind === "basswood" || kind === "walnut" || kind === "bamboo" || kind === "cherry";
  // 固定种子的伪随机，保证同一块板每次重建纹理一致
  let seed = 7;
  const rand = () => {
    seed = (seed * 16807) % 2147483647;
    return seed / 2147483647;
  };
  if (isWood) {
    const lines = Math.max(24, Math.round(height / 6));
    for (let i = 0; i < lines; i++) {
      const y0 = (i / lines) * height + rand() * 4;
      const amp = 1.5 + rand() * 4;
      const freq = 0.004 + rand() * 0.01;
      const phase = rand() * Math.PI * 2;
      const dark = rand() < 0.5;
      g2d.strokeStyle = dark ? `rgba(80, 45, 18, ${0.07 + rand() * 0.09})` : `rgba(255, 228, 190, ${0.04 + rand() * 0.06})`;
      g2d.lineWidth = 0.8 + rand() * 2.0;
      g2d.beginPath();
      for (let x = 0; x <= width; x += 8) {
        const y = y0 + Math.sin(x * freq + phase) * amp;
        if (x === 0) g2d.moveTo(x, y);
        else g2d.lineTo(x, y);
      }
      g2d.stroke();
    }
  }
  for (let i = 0; i < (width * height) / 110; i++) {
    g2d.fillStyle = rand() < 0.5 ? "rgba(0,0,0,0.035)" : "rgba(255,255,255,0.03)";
    g2d.fillRect(rand() * width, rand() * height, 1.5, 1.5);
  }
}

// 刀路 / 俯视视角下龙门与激光头半透明（2026-11-07 用户决定），透过它们看到落点与烧灼痕迹
export const GHOST_PRESETS = new Set(["fit", "top"]);
export const GHOST_FADE = 0.86;

/** level 0 = 实体，1 = 半透明；minimal 弹层的「看图案」完全隐去机台与龙门，只留真材木板与雕刻痕迹。 */
export function applyGhost(ctx, level) {
  if (!ctx?.ghostMats) return;
  if (ctx.minimal) {
    const hideMachine = level > 0.55;
    if (ctx.gantryGroup) ctx.gantryGroup.visible = !hideMachine;
    if (ctx.frameGroup) ctx.frameGroup.visible = !hideMachine;
    if (ctx.enclosureGroup) ctx.enclosureGroup.visible = !hideMachine;
    if (ctx.beamCoreMesh) ctx.beamCoreMesh.visible = Boolean(ctx.laserOn) && !hideMachine;
    if (ctx.beamHaloMesh) ctx.beamHaloMesh.visible = Boolean(ctx.laserOn) && !hideMachine;
    if (ctx.spotRingMesh) ctx.spotRingMesh.visible = !ctx.laserOn && !hideMachine;
    if (ctx.spotCenterMesh) ctx.spotCenterMesh.visible = !ctx.laserOn && !hideMachine;
    // 过渡段仍对龙门做柔和淡出，切回「看机器」时恢复满实体
    const fadeLevel = hideMachine ? 1 : level / 0.55;
    const ghosted = fadeLevel > 0.001;
    for (const entry of ctx.ghostMats) {
      const { mat } = entry;
      const transparent = entry.transparent || ghosted;
      if (mat.transparent !== transparent) {
        mat.transparent = transparent;
        mat.needsUpdate = true;
      }
      mat.opacity = entry.opacity * (1 - fadeLevel);
      mat.depthWrite = ghosted ? false : entry.depthWrite;
    }
    for (const entry of ctx.ghostMeshes || []) {
      entry.mesh.castShadow = entry.castShadow && !ghosted;
    }
    return;
  }
  const ghosted = level > 0.001;
  for (const entry of ctx.ghostMats) {
    const { mat } = entry;
    const transparent = entry.transparent || ghosted;
    if (mat.transparent !== transparent) {
      mat.transparent = transparent;
      mat.needsUpdate = true;
    }
    mat.opacity = entry.opacity * (1 - GHOST_FADE * level);
    mat.depthWrite = ghosted ? false : entry.depthWrite;
  }
  // 半透明时不再往板面投阴影
  for (const entry of ctx.ghostMeshes || []) {
    entry.mesh.castShadow = entry.castShadow && !ghosted;
  }
}

export function applyCoverVisibility(ctx, visible) {
  ctx?.enclosureGroup?.children.forEach((child) => {
    if (child.userData?.cover) child.visible = Boolean(visible);
  });
}

export function burnStroke(burn, powerRatio) {
  const p = Math.min(1, Math.max(0, Number(powerRatio) || 0.7));
  const alpha = Math.round((burn.style.base + burn.style.gain * p) * 20) / 20;
  return `rgba(${burn.style.rgb}, ${alpha})`;
}

/**
 * 把已完成的出光段增量画到板面画布上（2026-11-07）。
 * 只画新增部分；进度倒退、换刀路或改偏置时先铺回底纹再从头画。当前段只画到激光头所在位置。
 * 根据材料 `blend`（木头/皮革用 multiply 透出木纹，亚克力/氧化铝用 source-over 打白）叠色。
 */
export function updateBurnSurface(burn, { segs, completed, activeFraction, key, mapX, mapY }) {
  const g = burn?.g2d;
  if (!g) return;
  const rewind =
    completed < burn.drawnSeg ||
    (completed === burn.drawnSeg && burn.partial && activeFraction < burn.partialFrac - 1e-6);
  let dirty = false;
  if (burn.key !== key || rewind) {
    g.globalCompositeOperation = "source-over";
    g.drawImage(burn.base, 0, 0);
    burn.key = key;
    burn.drawnSeg = 0;
    burn.partial = null;
    burn.partialFrac = 0;
    dirty = true;
  }
  g.globalCompositeOperation = burn.style?.blend === "multiply" ? "multiply" : "source-over";
  g.lineJoin = "round";
  g.lineWidth = Math.max(2.4, 0.75 * burn.pxPerMm);
  const target = Math.min(completed, segs.length);
  if (target > burn.drawnSeg) {
    g.lineCap = "round";
    let style = "";
    let open = false;
    for (let i = burn.drawnSeg; i < target; i++) {
      const s = segs[i];
      if (!s.laserOn) continue;
      const st = burnStroke(burn, s.powerRatio);
      if (st !== style) {
        if (open) g.stroke();
        g.strokeStyle = st;
        g.beginPath();
        style = st;
        open = true;
      }
      const start = i === burn.drawnSeg && burn.partial ? burn.partial : s.from;
      g.moveTo(mapX(start.x), mapY(start.y));
      g.lineTo(mapX(s.to.x), mapY(s.to.y));
    }
    if (open) g.stroke();
    burn.drawnSeg = target;
    burn.partial = null;
    burn.partialFrac = 0;
    dirty = true;
  }
  const active = segs[burn.drawnSeg];
  if (active?.laserOn && activeFraction > 0 && activeFraction > burn.partialFrac) {
    const cur = {
      x: active.from.x + (active.to.x - active.from.x) * activeFraction,
      y: active.from.y + (active.to.y - active.from.y) * activeFraction,
    };
    const start = burn.partial || active.from;
    // 同一段分多次画时用平头端点，避免接缝处叠色出现深点
    g.lineCap = burn.partial ? "butt" : "round";
    g.strokeStyle = burnStroke(burn, active.powerRatio);
    g.beginPath();
    g.moveTo(mapX(start.x), mapY(start.y));
    g.lineTo(mapX(cur.x), mapY(cur.y));
    g.stroke();
    burn.partial = cur;
    burn.partialFrac = activeFraction;
    dirty = true;
  }
  g.globalCompositeOperation = "source-over";
  if (dirty) burn.texture.needsUpdate = true;
}

/** 径向渐变光斑贴图（激光落点辉光）。 */
export function makeGlowTexture() {
  const size = 128;
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  const g2d = canvas.getContext("2d");
  if (!g2d) return null;
  const grad = g2d.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
  grad.addColorStop(0, "rgba(255,255,255,1)");
  grad.addColorStop(0.18, "rgba(214,204,255,0.85)");
  grad.addColorStop(0.45, "rgba(124,92,255,0.32)");
  grad.addColorStop(1, "rgba(124,92,255,0)");
  g2d.fillStyle = grad;
  g2d.fillRect(0, 0, size, size);
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

/**
 * 全应用只建一个孪生渲染器（WebGL 上下文），离开页面时摘下画布留着下次复用（2026-11-08）。
 * 实测在 macOS WebKit 上每新建、丢弃一次 three.js 渲染器，图形进程就留下约 100 MB 不还，
 * 即使 dispose + forceContextLoss；复用同一个上下文后反复进出不再增长。上下文被系统回收时才重建。
 */
let sharedTwinRenderer = null;
export function acquireTwinRenderer() {
  if (sharedTwinRenderer && !sharedTwinRenderer.getContext().isContextLost()) return sharedTwinRenderer;
  sharedTwinRenderer?.dispose();
  sharedTwinRenderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, powerPreference: "high-performance" });
  return sharedTwinRenderer;
}

// 共享 WebGL 画布所有权栈：旧 /twin 页与新 TwinSheet 弹层并存期互斥，后挂载者接管、关闭后自动归还给下层。
const stageOwnerStack = [];

export function claimTwinStageOwner(owner, { onDisplaced, onReclaim } = {}) {
  const prevTop = stageOwnerStack[stageOwnerStack.length - 1];
  if (prevTop && prevTop.owner !== owner) {
    prevTop.onDisplaced?.();
  }
  const existingIdx = stageOwnerStack.findIndex((item) => item.owner === owner);
  if (existingIdx !== -1) stageOwnerStack.splice(existingIdx, 1);
  stageOwnerStack.push({ owner, onDisplaced, onReclaim });
}

export function releaseTwinStageOwner(owner) {
  const idx = stageOwnerStack.findIndex((item) => item.owner === owner);
  if (idx === -1) return;
  const wasTop = idx === stageOwnerStack.length - 1;
  stageOwnerStack.splice(idx, 1);
  if (wasTop) {
    const nextTop = stageOwnerStack[stageOwnerStack.length - 1];
    nextTop?.onReclaim?.();
  }
}

export function isActiveTwinStageOwner(owner) {
  const top = stageOwnerStack[stageOwnerStack.length - 1];
  return Boolean(top && top.owner === owner);
}

/**
 * WebGL 上下文丢失 / 恢复（GPU 重置、系统回收）：丢失时必须 preventDefault 才允许浏览器恢复；
 * 孪生按需渲染（无持续动画循环），恢复后若不主动请求一帧，画布会一直空白。
 * three.js 在 `webglcontextrestored` 里自行重置状态并重传资源；这里只负责标脏阴影并请求重绘。
 * 返回解绑函数，卸载时调用。
 */
export function bindContextLossRecovery(canvas, { onLost, onRestored } = {}) {
  if (!canvas || typeof canvas.addEventListener !== "function") return () => {};
  const handleLost = (event) => {
    event.preventDefault();
    onLost?.();
  };
  const handleRestored = () => {
    onRestored?.();
  };
  canvas.addEventListener("webglcontextlost", handleLost, false);
  canvas.addEventListener("webglcontextrestored", handleRestored, false);
  return () => {
    canvas.removeEventListener("webglcontextlost", handleLost, false);
    canvas.removeEventListener("webglcontextrestored", handleRestored, false);
  };
}

/** 高分屏最多按 1.5 倍渲染：比 2 倍少约 44% 像素，配合抗锯齿肉眼几乎看不出差别（2026-11-08）。 */
export const MAX_PIXEL_RATIO = 1.5;

/** 把 2D 画布尺寸清零，立即交还位图内存，不等垃圾回收（2026-11-08）。 */
export function releaseCanvas(canvas) {
  if (!canvas || typeof canvas.width !== "number") return;
  canvas.width = 0;
  canvas.height = 0;
}

export function materialColorHex(name = "", look = null) {
  const kind = look?.kind || materialKind(name);
  return (MATERIAL_LOOK_FALLBACK[kind] || MATERIAL_LOOK_FALLBACK.basswood).sideHex;
}

export function addMeshWithEdges(group, geometry, material, edgeColor = 0x94a3b8, edgeOpacity = 0.55) {
  const mesh = new THREE.Mesh(geometry, material);
  mesh.castShadow = !material.transparent;
  mesh.receiveShadow = true;
  // 实体件只留极淡的棱线，靠光照与阴影表现体积；透明亚克力保留彩色轮廓便于辨认
  const solid = !material.transparent;
  const edges = new THREE.LineSegments(
    new THREE.EdgesGeometry(geometry, 35),
    new THREE.LineBasicMaterial({
      color: solid ? 0xffffff : edgeColor,
      transparent: true,
      opacity: solid ? Math.min(0.12, edgeOpacity * 0.16) : edgeOpacity * 0.6,
      depthWrite: false,
    }),
  );
  mesh.add(edges);
  group.add(mesh);
  return mesh;
}

/**
 * 只依赖板材起点 / 雕刻起点的对象（板材、原点坐标轴、零点环）按位置摆放，
 * 改偏置时不重建整台机台（2026-11-05，避免拖动滑块时每次重建上百个网格）。
 */
export function placeOffsetObjects(ctx, { offsetX, offsetY, toolpathOffsetX, toolpathOffsetY, matWidth, matHeight, matThick }) {
  if (!ctx) return;
  ctx.slabMesh?.position.set(offsetX + matWidth / 2, matThick / 2, -(offsetY + matHeight / 2));
  ctx.originMarker?.position.set(toolpathOffsetX, 0, -toolpathOffsetY);
  if (ctx.homeRing) ctx.homeRing.visible = !ctx.minimal && (toolpathOffsetX > 0.01 || toolpathOffsetY > 0.01);
}

export function clampCoord(v, min, max) {
  const n = Number(v);
  if (!Number.isFinite(n)) return 0;
  return Math.min(max, Math.max(min, n));
}
