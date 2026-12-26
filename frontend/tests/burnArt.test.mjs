import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { processBurnPixels } = await ssrLoadModule("/src/materials/burnArt.js");

function makeBuffer(w, h, fill = [0, 0, 0, 0]) {
  const buf = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i += 1) {
    buf[i * 4] = fill[0];
    buf[i * 4 + 1] = fill[1];
    buf[i * 4 + 2] = fill[2];
    buf[i * 4 + 3] = fill[3];
  }
  return buf;
}

function setPx(buf, w, x, y, rgba) {
  const off = (y * w + x) * 4;
  buf[off] = rgba[0];
  buf[off + 1] = rgba[1];
  buf[off + 2] = rgba[2];
  buf[off + 3] = rgba[3];
}

function getPx(buf, w, x, y) {
  const off = (y * w + x) * 4;
  return [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
}

test("processBurnPixels（透明青色发光图）：压掉 a=90 光晕、精准裁切到墨迹边界、按材料重新上色", () => {
  const w = 100;
  const h = 80;
  const rgba = makeBuffer(w, h, [0, 0, 0, 0]);
  // 模拟真后端 preview_outline_rgba_with_options 的三层青色像素（带大留白）
  // 外围光晕 a=90 在 (18..42, 28..42)，主光束 a=220 在 (19..41, 29..41)，线芯 a=255 在 (20..40, 30..40)
  for (let x = 18; x <= 42; x += 1) {
    setPx(rgba, w, x, 28, [0, 229, 255, 90]);
    setPx(rgba, w, x, 42, [0, 229, 255, 90]);
  }
  for (let x = 19; x <= 41; x += 1) {
    setPx(rgba, w, x, 29, [0, 229, 255, 220]);
    setPx(rgba, w, x, 41, [0, 229, 255, 220]);
  }
  for (let x = 20; x <= 40; x += 1) {
    setPx(rgba, w, x, 30, [240, 252, 255, 255]);
    setPx(rgba, w, x, 40, [240, 252, 255, 255]);
  }

  // 1) 椴木：裁切后尺寸应严格等于主光束外框 23×13（彻底压掉 a=90 光晕与四周透明留白），颜色为暖焦褐
  const wood = processBurnPixels(rgba, w, h, { material: "椴木" });
  assert.equal(wood.isTransparent, true);
  assert.equal(wood.empty, false);
  assert.equal(wood.blend, "multiply");
  assert.deepEqual(wood.bounds, { minX: 19, minY: 29, maxX: 41, maxY: 41 });
  assert.equal(wood.width, 23);
  assert.equal(wood.height, 13);

  const corePx = getPx(wood.data, wood.width, 1, 1); // 对应原图 (20, 30) 线芯
  const beamPx = getPx(wood.data, wood.width, 0, 0); // 对应原图 (19, 29) 主光束
  assert.ok(corePx[0] > corePx[1] && corePx[1] > corePx[2], `椴木线芯应为焦褐色，实际 ${corePx}`);
  assert.ok(corePx[3] >= 230, `线芯应高不透明，实际 a=${corePx[3]}`);
  assert.ok(beamPx[0] > beamPx[2] && beamPx[3] > 160 && beamPx[3] < corePx[3], `主光束应为略浅暖焦边，实际 ${beamPx}`);

  // 2) 皮革 / 纸板：焦褐 multiply
  const leather = processBurnPixels(rgba, w, h, { material: "皮革" });
  const leatherCore = getPx(leather.data, leather.width, 1, 1);
  assert.equal(leather.blend, "multiply");
  assert.ok(leatherCore[0] > leatherCore[2] && leatherCore[0] < corePx[0], "皮革烧灼应比椴木更深焦褐");

  // 3) 阳极氧化铝：浅银白 normal
  const alu = processBurnPixels(rgba, w, h, { material: "阳极氧化铝" });
  const aluCore = getPx(alu.data, alu.width, 1, 1);
  assert.equal(alu.blend, "normal");
  assert.ok(aluCore[0] >= 220 && aluCore[1] >= 220 && aluCore[2] >= 220 && aluCore[3] >= 230, `氧化铝应呈浅色打标，实际 ${aluCore}`);

  // 4) 亚克力：磨砂白 normal，裁切尺寸不变且右下邻域含轻微凹蚀对比
  const acrylic = processBurnPixels(rgba, w, h, { material: "亚克力" });
  const acrylicCore = getPx(acrylic.data, acrylic.width, 1, 1);
  assert.equal(acrylic.blend, "normal");
  assert.equal(acrylic.width, 23);
  assert.equal(acrylic.height, 13);
  assert.ok(acrylicCore[0] >= 248 && acrylicCore[1] >= 250 && acrylicCore[2] >= 252, `亚克力线芯应为磨砂白，实际 ${acrylicCore}`);
});

test("processBurnPixels（不透明照片灰度图）：不裁切、白底全透明、保住灰度层次与细节", () => {
  const w = 20;
  const h = 10;
  // 整张不透明纯白底，含白(255)、浅灰(190)、中灰(128)、深黑(0)四档灰度
  const rgba = makeBuffer(w, h, [255, 255, 255, 255]);
  setPx(rgba, w, 4, 5, [190, 190, 190, 255]);
  setPx(rgba, w, 8, 5, [128, 128, 128, 255]);
  setPx(rgba, w, 12, 5, [0, 0, 0, 255]);

  const res = processBurnPixels(rgba, w, h, { material: "椴木" });
  assert.equal(res.isTransparent, false);
  assert.equal(res.width, w, "不透明照片不得裁切留白，确保真实物理幅面对齐");
  assert.equal(res.height, h);

  const whiteOut = getPx(res.data, w, 0, 0);
  const lightOut = getPx(res.data, w, 4, 5);
  const midOut = getPx(res.data, w, 8, 5);
  const blackOut = getPx(res.data, w, 12, 5);

  assert.equal(whiteOut[3], 0, "纯白背景应完全透明露出木纹");
  assert.ok(lightOut[3] > 20 && lightOut[3] < midOut[3], "浅灰应保留低不透明度");
  assert.ok(midOut[3] > lightOut[3] && midOut[3] < blackOut[3], "中灰应严格介于浅灰与深黑之间");
  assert.ok(blackOut[3] >= 230 && blackOut[0] > blackOut[2], "纯黑应为最深焦褐");
  assert.ok(lightOut[0] > blackOut[0], "浅烧处应偏暖浅褐、深烧处偏深炭褐");
});

test("processBurnPixels（多图层白底彩色预览）：蓝雕刻线与红切割线统一转为烧灼色，切割线更深", () => {
  const w = 16;
  const h = 16;
  const rgba = makeBuffer(w, h, [255, 255, 255, 255]);
  // 模拟 preview_layered_rgba：灰色位图 + 蓝色雕刻线 [24,100,171] + 红色切割线 [224,49,49]
  setPx(rgba, w, 3, 3, [140, 140, 140, 255]);
  setPx(rgba, w, 6, 6, [24, 100, 171, 255]);
  setPx(rgba, w, 9, 9, [224, 49, 49, 255]);

  const res = processBurnPixels(rgba, w, h, { material: "椴木" });
  assert.equal(res.isTransparent, false);
  assert.equal(res.empty, false);
  const bg = getPx(res.data, w, 0, 0);
  const rasterPx = getPx(res.data, w, 3, 3);
  const engravePx = getPx(res.data, w, 6, 6);
  const cutPx = getPx(res.data, w, 9, 9);

  assert.equal(bg[3], 0, "多图层白底应变为透明");
  assert.ok(rasterPx[3] > 60 && rasterPx[3] < engravePx[3], "灰度位图与矢量线深浅层次清晰");
  assert.ok(engravePx[0] > engravePx[2] && engravePx[3] > 180, `蓝色雕刻线应转为焦褐，实际 ${engravePx}`);
  assert.ok(cutPx[0] > cutPx[2] && cutPx[3] >= engravePx[3], `红色切割线应转为更深焦褐切缝，实际 ${cutPx}`);
});

test("processBurnPixels（空图 / 极淡透明图兜底）", () => {
  const empty = processBurnPixels(makeBuffer(10, 10, [0, 0, 0, 0]), 10, 10, { material: "椴木" });
  assert.equal(empty.empty, true);

  // 极淡半透明图（所有像素 alpha=60 <= 100）：自动降阈值保留内容，不输出全空
  const faint = makeBuffer(10, 10, [0, 0, 0, 0]);
  setPx(faint, 10, 4, 5, [0, 229, 255, 60]);
  const res = processBurnPixels(faint, 10, 10, { material: "椴木" });
  assert.equal(res.empty, false);
  assert.equal(res.width, 1);
  assert.equal(res.height, 1);
});
