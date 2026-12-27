import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { clearAndDispose, disposeObjectResources } from "../src/features/twin/threeDispose.js";

function resource(name, log) {
  return { name, dispose: () => log.push(name) };
}
function node(props = {}, children = []) {
  return {
    ...props,
    children,
    traverse(fn) { fn(this); this.children.forEach((child) => child.traverse(fn)); },
    clear() { this.children = []; return this; },
  };
}

test("递归释放几何体、材质与贴图；共享材质只释放一次", () => {
  const log = [];
  const shared = resource("mat-shared", log);
  const texture = { isTexture: true, ...resource("tex", log) };
  const matWithMap = { ...resource("mat-map", log), map: texture };
  const edges = node({ geometry: resource("geo-edges", log), material: resource("mat-edges", log) });
  const mesh = node({ geometry: resource("geo-a", log), material: shared }, [edges]);
  const mesh2 = node({ geometry: resource("geo-b", log), material: [shared, matWithMap] });
  const counts = disposeObjectResources(node({}, [mesh, mesh2]));
  assert.equal(counts.geometries, 3);
  assert.equal(counts.materials, 3);
  assert.equal(counts.textures, 1);
  assert.deepEqual(log.sort(), ["geo-a", "geo-b", "geo-edges", "mat-edges", "mat-map", "mat-shared", "tex"].sort());
});

test("ShaderMaterial uniforms 内的 DataTexture 也随材质一并释放，杜绝光栅掩码显存泄漏", () => {
  const log = [];
  const maskTex = { isTexture: true, ...resource("u-mask-tex", log) };
  const shaderMat = {
    ...resource("shader-mat", log),
    uniforms: {
      uMaskTex: { value: maskTex },
      uCurrentRow: { value: 10 },
    },
  };
  const rasterMesh = node({ geometry: resource("plane-geo", log), material: shaderMat });
  const group = node({}, [rasterMesh]);
  const counts = clearAndDispose(group);
  assert.deepEqual(counts, { geometries: 1, materials: 1, textures: 1 });
  assert.deepEqual(log.sort(), ["plane-geo", "shader-mat", "u-mask-tex"].sort());
});

test("clearAndDispose 先释放再清空，组本身保留可复用", () => {
  const log = [];
  const group = node({}, [node({ geometry: resource("g1", log), material: resource("m1", log) })]);
  const counts = clearAndDispose(group);
  assert.deepEqual(counts, { geometries: 1, materials: 1, textures: 0 });
  assert.equal(group.children.length, 0);
  assert.deepEqual(log, ["g1", "m1"]);
  assert.deepEqual(clearAndDispose(null), { geometries: 0, materials: 0, textures: 0 });
});

// 2026-11-08：卸载时不再丢弃 WebGL 上下文，改为全应用复用一个渲染器——macOS WebKit 上每新建、丢弃一次
// three.js 渲染器图形进程就留下约 100 MB（即使 forceContextLoss），复用后反复进出不再增长；
// 运行层面的回归见 tests/twin-render.browser.mjs（上下文个数、静止不重画）。
test("TwinStage3D：每次重建前释放显存，偏置变化不重建机台，卸载时释放场景并复用渲染器", () => {
  const source = [
    "../src/features/twin/TwinStage3D.jsx",
    "../src/features/twin/twinStageScene.js",
    "../src/features/twin/twinStagePoseSync.js",
    "../src/features/twin/useTwinStageOrbit.js",
    "../src/twin/stageVisuals.js",
    "../src/twin/buildMachineScene.js",
    "../src/twin/buildToolpathLines.js",
  ]
    .map((rel) => readFileSync(new URL(rel, import.meta.url), "utf8"))
    .join("\n");
  assert.doesNotMatch(source, /\b\w+Group\.clear\(\)/, "不得再直接 group.clear() 而不释放资源");
  assert.match(source, /clearAndDispose\(toolpathGroup\)/);
  assert.match(source, /disposeObjectResources\(scene\)/);
  assert.match(source, /renderer = acquireTwinRenderer\(\)/, "挂载时取共享渲染器");
  assert.equal((source.match(/new THREE\.WebGLRenderer\(/g) || []).length, 1, "只允许在 acquireTwinRenderer 里新建渲染器");
  assert.match(source, /object\.shadow\?\.dispose\?\.\(\)/, "阴影贴图不在材质上，要单独释放");
  assert.match(source, /roomEnvironment\.dispose\(\)/, "生成反射贴图用的临时场景要释放");
  assert.match(source, /releaseCanvas\(ctx\?\.burn\?\.canvas\)/, "卸载时清零烧灼画布");
  const machineDeps = source.match(/\}, \[xMax, yMax, zMax, matWidth, matHeight, matThick, matName\]\);/);
  assert.ok(machineDeps, "机台重建依赖不得包含 offsetX/offsetY/toolpathOffset");
});

test("computeBurnCanvasSpec 长边封顶 1536px 且 pxPerMm 与画布尺寸一致，杜绝大幅面 OOM", async () => {
  const { computeBurnCanvasSpec } = await import("../src/twin/buildMachineScene.js");
  const small = computeBurnCanvasSpec(100, 100);
  assert.equal(small.pxPerMm, 12);
  assert.equal(small.width, 1200);
  assert.equal(small.height, 1200);

  const large = computeBurnCanvasSpec(2000, 2000);
  assert.equal(large.width, 1536);
  assert.equal(large.height, 1536);
  assert.ok(Math.abs(large.pxPerMm - 1536 / 2000) < 1e-9);

  const wide = computeBurnCanvasSpec(4000, 1000);
  assert.equal(wide.width, 1536);
  assert.equal(wide.height, 384);
  assert.ok(wide.width <= 1536 && wide.height <= 1536);

  // 窄长条工件：高度被钳制到最小 16px 时，pxPerMmX / pxPerMmY 各自与真实画布像素对齐
  const strip = computeBurnCanvasSpec(2000, 10);
  assert.equal(strip.width, 1536);
  assert.equal(strip.height, 16);
  assert.ok(Math.abs(strip.pxPerMmX * 2000 - strip.width) < 1e-9);
  assert.ok(Math.abs(strip.pxPerMmY * 10 - strip.height) < 1e-9);
});

test("disposeObjectResources 调用 InstancedMesh.dispose() 释放 instanceMatrix 缓冲", () => {
  const log = [];
  const inst = node({
    isInstancedMesh: true,
    geometry: resource("inst-geo", log),
    material: resource("inst-mat", log),
    dispose: () => log.push("inst-mesh-dispose"),
  });
  const group = node({}, [inst]);
  const counts = clearAndDispose(group);
  assert.deepEqual(counts, { geometries: 1, materials: 1, textures: 0 });
  assert.ok(log.includes("inst-mesh-dispose"), "必须调用 InstancedMesh.dispose()");
  assert.ok(log.includes("inst-geo"));
  assert.ok(log.includes("inst-mat"));
});

test("mergeGroupStaticMeshes 合并护罩网格时，提升到父级的未合并棱线继承 userData.cover 并随护罩隐藏", async () => {
  const THREE = await import("three");
  const { mergeGroupStaticMeshes } = await import("../src/twin/buildMachineScene.js");
  const { applyCoverVisibility } = await import("../src/twin/stageVisuals.js");

  const enclosureGroup = new THREE.Group();
  const sharedAcrylicMat = new THREE.MeshPhysicalMaterial({ color: 0xf97316, transparent: true, opacity: 0.25 });

  // 两个同材质护罩板，分别挂一条不同透明度的独立棱线（桶内仅 1 条不会被合并，必须随父板提升）
  const topAcrylic = new THREE.Mesh(new THREE.BoxGeometry(10, 2, 10), sharedAcrylicMat);
  topAcrylic.userData.cover = true;
  const topEdge = new THREE.LineSegments(
    new THREE.EdgesGeometry(topAcrylic.geometry),
    new THREE.LineBasicMaterial({ color: 0xfb923c, transparent: true, opacity: 0.33 }),
  );
  topAcrylic.add(topEdge);

  const frontAcrylic = new THREE.Mesh(new THREE.BoxGeometry(10, 8, 2), sharedAcrylicMat);
  frontAcrylic.userData.cover = true;
  const frontEdge = new THREE.LineSegments(
    new THREE.EdgesGeometry(frontAcrylic.geometry),
    new THREE.LineBasicMaterial({ color: 0xfb923c, transparent: true, opacity: 0.30 }),
  );
  frontAcrylic.add(frontEdge);

  enclosureGroup.add(topAcrylic, frontAcrylic);
  mergeGroupStaticMeshes(enclosureGroup);

  applyCoverVisibility({ enclosureGroup }, false);
  const visibleChildren = [];
  enclosureGroup.traverse((obj) => {
    if (obj !== enclosureGroup && obj.visible) visibleChildren.push(obj);
  });
  assert.equal(visibleChildren.length, 0, "关闭护罩后不得残留悬浮可见的亚克力棱线");

  applyCoverVisibility({ enclosureGroup }, true);
  assert.equal(topEdge.userData.cover, true);
  assert.equal(frontEdge.userData.cover, true);
  assert.equal(topEdge.visible, true);
  assert.equal(frontEdge.visible, true);

  clearAndDispose(enclosureGroup);
});
