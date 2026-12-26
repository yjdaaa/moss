// 三维舞台深浅主题调色板（styles.md 3.6）：
// 切换浅色 / 深色主题时，原地更新灯光、地面阴影、地台渐变与刀路着色器颜色，绝不重建 Three.js 场景，
// 以保留用户的观察视角与当前播放进度。

export const STAGE_PALETTES = Object.freeze({
  light: Object.freeze({
    theme: "light",
    hemiSky: 0xffffff,
    hemiGround: 0xd8dce6,
    hemiIntensity: 1.05,
    keyColor: 0xfff8f0,
    keyIntensity: 2.35,
    rimColor: 0xc2d4ff,
    rimIntensity: 0.9,
    environmentIntensity: 0.68,
    exposure: 1.08,
    shadowOpacity: 0.22,
    floorDiscStops: Object.freeze([
      [0, "rgba(30, 41, 59, 0.11)"],
      [0.6, "rgba(30, 41, 59, 0.045)"],
      [1, "rgba(30, 41, 59, 0)"],
    ]),
    todoLineRgb: Object.freeze([0 / 255, 104 / 255, 217 / 255]),
    rapidColor: 0x4f46e5,
    rapidOpacity: 0.42,
    arrowColor: 0x6366f1,
    arrowOpacity: 0.56,
    envelopeColor: 0x475569,
    envelopeOpacity: 0.3,
    workAreaColor: 0x0068d9,
    workAreaOpacity: 0.55,
    spotRingColor: 0x0071e3,
    spotCenterColor: 0x1c1c1e,
    cursorIdleColor: 0x0071e3,
    cursorFireColor: 0xe0182e,
    beamCoreColor: 0xfff5eb,
    beamHaloColor: 0xff5a2c,
    spotLightColor: 0xff7043,
    fallback: Object.freeze({
      bedFill: "#e4e6ee",
      bedStroke: "#94a3b8",
      slabFill: "rgba(214, 181, 131, 0.72)",
      slabStroke: "#9a6c34",
      cutStroke: "#0068d9",
      rapidStroke: "rgba(79, 70, 229, 0.45)",
      rasterFill: "rgba(0, 104, 217, 0.22)",
      rasterStroke: "#0068d9",
      crosshair: "#167934",
      headIdle: "#167934",
      headFire: "#e0182e",
    }),
  }),
  dark: Object.freeze({
    theme: "dark",
    hemiSky: 0xe8eefc,
    hemiGround: 0x1a1f2b,
    hemiIntensity: 0.78,
    keyColor: 0xfff4e6,
    keyIntensity: 2.2,
    rimColor: 0x9db4ff,
    rimIntensity: 1.15,
    environmentIntensity: 0.55,
    exposure: 1.05,
    shadowOpacity: 0.4,
    floorDiscStops: Object.freeze([
      [0, "rgba(148, 163, 200, 0.16)"],
      [0.6, "rgba(120, 130, 170, 0.07)"],
      [1, "rgba(120, 130, 170, 0)"],
    ]),
    todoLineRgb: Object.freeze([103 / 255, 232 / 255, 249 / 255]),
    rapidColor: 0xa78bfa,
    rapidOpacity: 0.55,
    arrowColor: 0xc4b5fd,
    arrowOpacity: 0.7,
    envelopeColor: 0xffffff,
    envelopeOpacity: 0.32,
    workAreaColor: 0x8b7bff,
    workAreaOpacity: 0.75,
    spotRingColor: 0x7dd3fc,
    spotCenterColor: 0xffffff,
    cursorIdleColor: 0x7dd3fc,
    cursorFireColor: 0xa78bfa,
    beamCoreColor: 0xe4dcff,
    beamHaloColor: 0x7c5cff,
    spotLightColor: 0x8b7bff,
    fallback: Object.freeze({
      bedFill: "#161d2f",
      bedStroke: "#64748b",
      slabFill: "rgba(180, 123, 68, 0.48)",
      slabStroke: "#fbbf24",
      cutStroke: "#38bdf8",
      rapidStroke: "rgba(167, 139, 250, 0.45)",
      rasterFill: "rgba(56, 189, 248, 0.22)",
      rasterStroke: "#38bdf8",
      crosshair: "#34d399",
      headIdle: "#34d399",
      headFire: "#ff3b5c",
    }),
  }),
});

/** 根据主题名（`"light"` / `"dark"`）返回对应的三维舞台调色板。 */
export function stagePalette(theme = "dark") {
  return theme === "light" ? STAGE_PALETTES.light : STAGE_PALETTES.dark;
}

/**
 * 原地重绘影棚地台渐变画布（复用现有 CanvasTexture，不新建 GPU 对象）。
 */
export function paintFloorDisc(canvas, palette) {
  if (!canvas || typeof canvas.getContext !== "function") return;
  const ctx2d = canvas.getContext("2d");
  if (!ctx2d) return;
  const w = canvas.width || 256;
  const h = canvas.height || 256;
  const cx = w / 2;
  const cy = h / 2;
  const r = Math.min(cx, cy);
  ctx2d.clearRect(0, 0, w, h);
  const grad = ctx2d.createRadialGradient(cx, cy, 0, cx, cy, r);
  for (const [stop, color] of palette.floorDiscStops) {
    grad.addColorStop(stop, color);
  }
  ctx2d.fillStyle = grad;
  ctx2d.fillRect(0, 0, w, h);
}

/**
 * 原地将主题调色板应用到已有 Three.js 场景上下文：只改颜色、灯光与 Uniform，不重建任何几何体或材质。
 * @param {object} ctx TwinStage3D 场景上下文
 * @param {"light"|"dark"} theme 目标主题
 * @param {{ brightMode?: boolean }} [options] 兼容旧 TwinPage 的暗场/亮场灯光开关
 */
export function applyStagePalette(ctx, theme = "dark", { brightMode = true } = {}) {
  if (!ctx) return null;
  const p = stagePalette(theme);
  ctx.theme = p.theme;
  ctx.palette = p;

  const dimScale = p.theme === "dark" && !brightMode ? 0.62 : 1;
  if (ctx.hemiLight) {
    ctx.hemiLight.color?.setHex?.(p.hemiSky);
    ctx.hemiLight.groundColor?.setHex?.(p.hemiGround);
    ctx.hemiLight.intensity = p.theme === "dark" && !brightMode ? 0.4 : p.hemiIntensity;
  }
  if (ctx.keyLight) {
    ctx.keyLight.color?.setHex?.(p.keyColor);
    ctx.keyLight.intensity = p.theme === "dark" && !brightMode ? 1.5 : p.keyIntensity;
  }
  if (ctx.rimLight) {
    ctx.rimLight.color?.setHex?.(p.rimColor);
    ctx.rimLight.intensity = p.theme === "dark" && !brightMode ? 1.4 : p.rimIntensity;
  }
  if (ctx.scene) {
    ctx.scene.environmentIntensity = p.theme === "dark" && !brightMode ? 0.3 : p.environmentIntensity;
  }
  if (ctx.renderer) {
    ctx.renderer.toneMappingExposure = p.theme === "dark" && !brightMode ? 0.85 : p.exposure;
  }
  if (ctx.shadowFloorMat) {
    ctx.shadowFloorMat.opacity = p.shadowOpacity * dimScale;
  }
  if (ctx.floorDiscCanvas && ctx.floorDiscTex) {
    paintFloorDisc(ctx.floorDiscCanvas, p);
    ctx.floorDiscTex.needsUpdate = true;
  }
  if (ctx.workAreaMat) {
    ctx.workAreaMat.color?.setHex?.(p.workAreaColor);
    ctx.workAreaMat.opacity = p.workAreaOpacity;
  }
  if (ctx.envelopeLine?.material) {
    ctx.envelopeLine.material.color?.setHex?.(p.envelopeColor);
    ctx.envelopeLine.material.opacity = p.envelopeOpacity;
  }
  if (ctx.rapidLine?.material) {
    ctx.rapidLine.material.color?.setHex?.(p.rapidColor);
    ctx.rapidLine.material.opacity = p.rapidOpacity;
  }
  if (ctx.arrowLine?.material) {
    ctx.arrowLine.material.color?.setHex?.(p.arrowColor);
    ctx.arrowLine.material.opacity = p.arrowOpacity;
  }
  if (ctx.rasterMesh?.material?.uniforms?.uTodoColor?.value?.set) {
    ctx.rasterMesh.material.uniforms.uTodoColor.value.set(
      p.todoLineRgb[0],
      p.todoLineRgb[1],
      p.todoLineRgb[2],
    );
  }
  if (ctx.vectorCutLine?.material?.uniforms?.uTodoColor?.value?.set) {
    ctx.vectorCutLine.material.uniforms.uTodoColor.value.set(
      p.todoLineRgb[0],
      p.todoLineRgb[1],
      p.todoLineRgb[2],
    );
  }
  if (ctx.spotRingMesh?.material) {
    ctx.spotRingMesh.material.color?.setHex?.(p.spotRingColor);
  }
  if (ctx.spotCenterMesh?.material) {
    ctx.spotCenterMesh.material.color?.setHex?.(p.spotCenterColor);
  }
  if (ctx.beamCoreMesh?.material) {
    ctx.beamCoreMesh.material.color?.setHex?.(p.beamCoreColor);
  }
  if (ctx.beamHaloMesh?.material) {
    ctx.beamHaloMesh.material.color?.setHex?.(p.beamHaloColor);
  }
  if (ctx.spotPointLight) {
    ctx.spotPointLight.color?.setHex?.(p.spotLightColor);
  }
  if (ctx.cursorXLine?.material) {
    ctx.cursorXLine.material.color?.setHex?.(ctx.laserOn ? p.cursorFireColor : p.cursorIdleColor);
  }
  ctx.requestRender?.();
  return p;
}
