// 用同一画板手填宽度时的 16 单位留白导出作参照，逐边比较混排图的墨迹。
import assert from "node:assert/strict";
import { openTestPage, registerFixtureMount } from "./_harness.mjs";

// 不同尺寸画布的 GPU 分块会改变抗锯齿舍入，逐像素比对统一用软件栅格化。
const { page, fixtureUrl, close } = await openTestPage({
  browserWs: "",
  launchOptions: { args: ["--disable-accelerated-2d-canvas"] },
});
try {
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const { useDrawBoardIO } = await import("/src/features/draw/useDrawBoardIO.js");
    const { extractSvgVectors } = await import("/src/shared/engrave/svgImport.js");
    const elements = [];
    const files = {};
    const api = {
      getSceneElements: () => elements,
      getAppState: () => ({}),
      getFiles: () => files,
      addFiles: (items) => items.forEach((item) => { files[item.id] = item; }),
    };
    function Harness() {
      const io = useDrawBoardIO({ excalidrawAPI: api, excalidrawApiRef: { current: api }, drawMode: "raster" });
      window.exportMixed = async (lines, layered) => {
        elements.length = 0;
        const parsed = extractSvgVectors('<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 100 50"><rect width="100" height="50" fill="red"/></svg>');
        const svg = io.buildImportedVectorElement({ ...parsed, name: "red.svg" });
        elements.push(svg, ...lines);
        const rasterLayerElements = layered ? elements.slice() : null;
        if (layered) elements.push({ ...lines[0], id: "engrave", x: 0, y: 0, width: 400, height: 200, strokeWidth: 1 });
        const reference = await io.exportScene({ forLaser: true, previewForm: { width_mm: "80" }, exportElementsOverride: rasterLayerElements });
        const result = await io.exportScene({ forLaser: true, previewForm: {}, rasterLayerElements });
        const read = async (blob) => {
          const img = await createImageBitmap(blob);
          const canvas = document.createElement("canvas");
          const w = canvas.width = img.width;
          const h = canvas.height = img.height;
          const ctx = canvas.getContext("2d");
          ctx.drawImage(img, 0, 0);
          img.close();
          const data = ctx.getImageData(0, 0, w, h).data;
          let left = w, top = h, right = 0, bottom = 0;
          for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
            const i = (y * w + x) * 4;
            if (data[i] > 200 && data[i + 1] < 128) {
              left = Math.min(left, x);
              right = Math.max(right, x);
              top = Math.min(top, y);
              bottom = Math.max(bottom, y);
            }
          }
          const sides = [0, 0, 0, 0];
          for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
            if (data[(y * w + x) * 4] >= 128) continue;
            if (x < left) sides[0]++;
            if (x > right) sides[1]++;
            if (y < top) sides[2]++;
            if (y > bottom) sides[3]++;
          }
          return { w, h, sides, left, top, svg: [right - left + 1, bottom - top + 1] };
        };
        return {
          reference: await read(reference.blob),
          actual: await read(result.rasterBlob || result.blob),
          frame: result.rasterFrame || result.imageFrame,
          main: result.imageFrame,
        };
      };
      return null;
    }
    createRoot(rootEl).render(React.createElement(Harness));
  });
  await page.goto(fixtureUrl);
  await page.waitForFunction(() => typeof window.exportMixed === "function");
  const box = { type: "rectangle", id: "box", x: -20, y: -20, width: 440, height: 240, angle: 0,
    strokeWidth: 8, strokeStyle: "solid", strokeColor: "#000", backgroundColor: "transparent", roughness: 0, opacity: 100, seed: 42 };
  const pen = { ...box, type: "freedraw", strokeWidth: 4, simulatePressure: true, pressures: [],
    points: [
      ...Array.from({ length: 110 }, (_, i) => [i * 4, 0]),
      ...Array.from({ length: 60 }, (_, i) => [440, i * 4]),
      ...Array.from({ length: 110 }, (_, i) => [440 - i * 4, 240]),
      ...Array.from({ length: 61 }, (_, i) => [0, 240 - i * 4]),
    ] };
  const curve = { ...box, type: "line", strokeWidth: 4, roundness: { type: 2 }, width: 440, height: 240,
    points: [[0, 120], [30, 12], [220, 0], [410, 12], [440, 120], [410, 228], [220, 240], [30, 228], [0, 120]] };
  const arrow = { ...box, type: "arrow", id: "arrow", x: -22, y: 100, width: 444, height: 0, strokeWidth: 4,
    points: [[0, 0], [444, 0]], startArrowhead: "circle", endArrowhead: "circle" };
  const cases = [
    ["box", [box]], ["pen", [pen]], ["curve", [curve, arrow]], ["layer", [box], true],
    ["rough", [{ ...box, angle: 0.06, roughness: 2 }]],
  ];
  const results = {};
  for (const [name, lines, layered] of cases) {
    results[name] = await page.evaluate(([els, layer]) => window.exportMixed(els, layer), [lines, layered]);
  }
  console.log("边缘像素", JSON.stringify(results));
  for (const [name, { frame, reference, actual, main }] of Object.entries(results)) {
    assert.deepEqual(actual.svg, [1600, 800], name);
    assert.ok(reference.sides.every((count) => count > 0), name);
    // 参照固定留 16 单位，最粗的手写笔迹在参照里也会差一点点，所以只要求不比它少
    actual.sides.forEach((count, i) => assert.ok(count >= reference.sides[i], `${name} 第 ${i + 1} 边被切：${count} < ${reference.sides[i]}`));
    assert.ok(Math.abs(frame.width * 4 - actual.w) < 1 && Math.abs(frame.height * 4 - actual.h) < 1, name);
    assert.ok(Math.abs(frame.x * 4 + actual.left) <= 1 && Math.abs(frame.y * 4 + actual.top) <= 1, name + " 图层对位");
    if (name === "box" || name === "layer") {
      assert.deepEqual(frame, { x: -24, y: -24, width: 448, height: 248 });
      assert.deepEqual(main, frame);
    }
  }
} finally {
  await close();
}
