import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";
import {
  aiEditUndoValid,
  bitmapThickenRadiusPx,
  createAiEditUndo,
  CUT_FRAME_STROKE_COLOR,
  cutFrameSkeletons,
  DRAW_AI_CANVAS_PX_PER_MM,
  drawAiElementKind,
  elementSizeMm,
  MAX_VECTOR_STROKE_WIDTH,
  resizedBitmapGeometry,
  resolveDrawAiSelection,
  restoreFromAiEditUndo,
  thickerStrokeWidth,
  thinnerStrokeWidth,
  parseDrawAiInstruction,
  scaledElementGeometry,
  shouldParseWithDrawTextModel,
  validateDrawAiActions,
  validatePostParseSelectionAndReadiness,
  fitInsideBox,
  vectorExportScale,
  isTransformedBitmap,
  assignUnlayeredToDefaultLayers,
} from "../src/features/draw/drawAiEdit.js";

const rect = (id, extra = {}) => ({ id, type: "rectangle", x: 0, y: 0, width: 40, height: 20, strokeWidth: 2, ...extra });
const bitmap = (id, extra = {}) => ({ id, type: "image", fileId: `f-${id}`, x: 10, y: 20, width: 200, height: 100, ...extra });
const svgImage = (id) => bitmap(id, { customData: { moss_vector: { version: 1 } } });

test("element kinds separate bitmap, imported vector, plain vector, text and reference photos", () => {
  assert.equal(drawAiElementKind(bitmap("a")), "bitmap");
  assert.equal(drawAiElementKind(svgImage("b")), "vector_image");
  assert.equal(drawAiElementKind(rect("c")), "vector");
  assert.equal(drawAiElementKind({ id: "d", type: "freedraw" }), "vector");
  assert.equal(drawAiElementKind({ id: "e", type: "text" }), "text");
  assert.equal(drawAiElementKind(rect("f", { isDeleted: true })), "other");
});

test("selection: none hides, multi hints, single enables per kind with reasons", () => {
  const elements = [bitmap("bmp"), rect("vec"), svgImage("svg"), { id: "txt", type: "text" }, rect("gone", { isDeleted: true })];
  assert.equal(resolveDrawAiSelection(elements, []).mode, "none");
  assert.equal(resolveDrawAiSelection(elements, ["gone"]).mode, "none", "已删除的不算选中");
  assert.equal(resolveDrawAiSelection(elements, ["bmp", "vec"]).mode, "multi");

  const bmp = resolveDrawAiSelection(elements, ["bmp"]);
  assert.equal(bmp.mode, "single");
  assert.deepEqual(bmp.actions, { thicken: "", thin: "", denoise: "", cut_frame: "", ai_edit: "" });

  const vec = resolveDrawAiSelection(elements, ["vec"]);
  assert.equal(vec.actions.thicken, "");
  assert.match(vec.actions.denoise, /只用于位图/);
  assert.match(vec.actions.ai_edit, /只能用在图片/);
  assert.match(resolveDrawAiSelection([rect("thin", { strokeWidth: 1 })], ["thin"]).actions.thin, /最细/);
  assert.equal(vec.actions.cut_frame, "");

  const svg = resolveDrawAiSelection(elements, ["svg"]);
  assert.match(svg.actions.thicken, /SVG/);
  assert.equal(svg.actions.cut_frame, "", "导入 SVG 也能加外框（前端导出成位图再算）");

  assert.match(resolveDrawAiSelection(elements, ["txt"]).actions.thicken, /字号/);
  const thickest = resolveDrawAiSelection([rect("max", { strokeWidth: MAX_VECTOR_STROKE_WIDTH })], ["max"]);
  assert.match(thickest.actions.thicken, /最粗/);
});

test("a shape with its bound text counts as one selection", () => {
  const elements = [rect("box"), { id: "label", type: "text", containerId: "box" }];
  const sel = resolveDrawAiSelection(elements, ["box", "label"]);
  assert.equal(sel.mode, "single");
  assert.equal(sel.element.id, "box");
});

test("sizes, radius and stroke width conversions", () => {
  assert.deepEqual(elementSizeMm({ width: 200, height: -100 }), {
    width_mm: 200 / DRAW_AI_CANVAS_PX_PER_MM,
    height_mm: 100 / DRAW_AI_CANVAS_PX_PER_MM,
  });
  assert.equal(bitmapThickenRadiusPx(2000, 50), 8, "40 px/mm × 0.2 mm");
  assert.equal(bitmapThickenRadiusPx(100, 50), 1, "至少 1 像素");
  assert.equal(bitmapThickenRadiusPx(20000, 10), 20, "封顶 20");
  assert.equal(bitmapThickenRadiusPx(0, 50), 1);
  assert.equal(thickerStrokeWidth(1), 2);
  assert.equal(thickerStrokeWidth(4), 6);
  assert.equal(thickerStrokeWidth(15), MAX_VECTOR_STROKE_WIDTH);
});

test("padded bitmap grows around its centre", () => {
  const geo = resizedBitmapGeometry({ x: 10, y: 20, width: 100, height: 50 }, { width: 200, height: 100 }, { width: 220, height: 120 });
  assert.deepEqual(geo, { x: 5, y: 15, width: 110, height: 60 });
  assert.deepEqual(
    resizedBitmapGeometry({ x: 1, y: 2, width: 3, height: 4 }, { width: 0, height: 0 }, { width: 10, height: 10 }),
    { x: 1, y: 2, width: 3, height: 4 },
    "原尺寸未知时不变",
  );
});

test("cut frame mm paths become closed red lines on the canvas, honouring rotation", () => {
  const square = [[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]];
  const [line] = cutFrameSkeletons([square], { x: 100, y: 50, width: 40, height: 40 });
  assert.equal(line.type, "line");
  assert.equal(line.strokeColor, CUT_FRAME_STROKE_COLOR);
  assert.deepEqual([line.x, line.y], [100, 50]);
  assert.deepEqual(line.points, [[0, 0], [40, 0], [40, 40], [0, 40], [0, 0]], "1 mm = 4 画布单位，首尾闭合");
  assert.equal(line.customData.moss_cut_frame, true);

  const [turned] = cutFrameSkeletons([square], { x: 100, y: 50, width: 40, height: 40, angle: Math.PI / 2 });
  // 绕元素中心 (120, 70) 转 90°：左上角 (100, 50) → (140, 50)
  assert.ok(Math.abs(turned.x - 140) < 1e-9 && Math.abs(turned.y - 50) < 1e-9, `${turned.x}, ${turned.y}`);
  assert.deepEqual(turned.points.at(-1), [0, 0]);
  assert.equal(cutFrameSkeletons([[[0, 0], [1, 1]]], { x: 0, y: 0, width: 4, height: 4 }).length, 0, "点太少的路径丢弃");
});

test("undo snapshot is valid only until the canvas changes again, and restores originals", () => {
  const original = rect("vec", { strokeWidth: 2, version: 3 });
  const edited = { ...original, strokeWidth: 4, version: 4 };
  const frame = { id: "frame", type: "line", version: 1 };
  const undo = createAiEditUndo({ before: [original], addedIds: ["frame"], layers: { a: 1 }, sceneRevAfter: "rev-2", label: "加粗线条" });
  assert.equal(aiEditUndoValid(undo, "rev-2"), true);
  assert.equal(aiEditUndoValid(undo, "rev-3"), false, "之后又画了东西就作废");
  assert.equal(aiEditUndoValid(null, "rev-2"), false);
  const withLayers = createAiEditUndo({ before: [], sceneRevAfter: "rev-2", layersKeyAfter: "L1", label: "x" });
  assert.equal(aiEditUndoValid(withLayers, "rev-2", "L1"), true);
  assert.equal(aiEditUndoValid(withLayers, "rev-2", "L2"), false, "之后在图层面板改过也作废");
  original.x = 999;
  assert.equal(undo.before.get("vec").x, 0, "快照存副本，不受原对象原地修改影响");
  const restored = restoreFromAiEditUndo(undo, [edited, frame, rect("other")], () => 7);
  assert.equal(restored[0].strokeWidth, 2);
  assert.equal(restored[0].version, 5, "版本号继续往上加");
  assert.equal(restored[0].versionNonce, 7);
  assert.equal(restored[1].isDeleted, true, "新加的外框删掉");
  assert.equal(restored[2].id, "other");
  assert.equal(restored[2].version, undefined, "无关元素不动");
});

test("selection bar renders by mode", async () => {
  const { DrawSelectionAiBar } = await ssrLoadModule("/src/components/draw/DrawSelectionAiBar.jsx");
    const render = (props) =>
      renderToStaticMarkup(React.createElement(DrawSelectionAiBar, { onAction() {}, onUndo() {}, working: "", ...props }));
    const none = resolveDrawAiSelection([], []);
    assert.equal(render({ selection: none, canUndo: false }), "", "未选中且没有可撤回的修改时不显示");
    assert.match(render({ selection: none, canUndo: true, undoLabel: "去杂点" }), /撤回本次修改（去杂点）/);
    const multi = resolveDrawAiSelection([rect("a"), rect("b")], ["a", "b"]);
    const multiHtml = render({ selection: multi, canUndo: false });
    assert.match(multiHtml, /请单选 1 个图形再微调/);
    assert.doesNotMatch(multiHtml, /加粗线条/);
    const vec = resolveDrawAiSelection([rect("a")], ["a"]);
    const html = render({ selection: vec, canUndo: false });
    assert.match(html, /id="draw-ai-bar-thicken"/);
    assert.match(html, /id="draw-ai-bar-denoise"[^>]*disabled=""/, "矢量的去杂点禁用");
    assert.match(html, /id="draw-ai-bar-cut-frame"/);
    assert.match(render({ selection: vec, canUndo: false, working: "thicken" }), /加粗线条中\.\.\./);
});

test("one-line instructions: local rules first, everything else goes to AI edit", () => {
  assert.equal(parseDrawAiInstruction("   "), null);
  assert.equal(parseDrawAiInstruction("线条加粗一点").action, "thicken");
  assert.equal(parseDrawAiInstruction("太细了").action, "thicken");
  assert.equal(parseDrawAiInstruction("太粗了细一点").action, "thin");
  assert.equal(parseDrawAiInstruction("去掉杂点").action, "denoise");
  assert.equal(parseDrawAiInstruction("加个外框要能挂起来").action, "cut_frame");
  assert.deepEqual(parseDrawAiInstruction(" 给它戴顶帽子 "), { action: "ai_edit", instruction: "给它戴顶帽子" });
  assert.deepEqual(parseDrawAiInstruction("缩到 80 mm 宽"), { action: "scale_to_mm", width_mm: 80, instruction: "缩到 80 mm 宽" });
  assert.deepEqual(parseDrawAiInstruction("挪到切割层"), { action: "move_to_layer", layer: "cut", instruction: "挪到切割层" });
  assert.equal(parseDrawAiInstruction("缩到 80mm 宽并挪到切割层").action, "ai_edit", "复合尺寸+换层交给文本模型解析");
  assert.equal(thinnerStrokeWidth(3), 2);
  assert.equal(thinnerStrokeWidth(6), 4);
  assert.equal(thinnerStrokeWidth(1), 1);
});

test("scaledElementGeometry scales around center for shapes, polylines and text, and validates bounds", () => {
  const geo = scaledElementGeometry({ id: "r1", type: "rectangle", x: 100, y: 50, width: 80, height: 40 }, { width_mm: 40 });
  assert.deepEqual(geo, { x: 60, y: 30, width: 160, height: 80 }, "20mm → 40mm 宽，绕中心等比放大 2 倍");
  const line = scaledElementGeometry(
    { id: "l1", type: "line", x: 10, y: 10, width: 40, height: 20, points: [[0, 0], [40, 20]] },
    { width_mm: 20 },
  );
  assert.deepEqual(line.points, [[0, 0], [80, 40]]);
  const txt = scaledElementGeometry({ id: "t1", type: "text", x: 0, y: 0, width: 40, height: 20, fontSize: 16 }, { width_mm: 20 });
  assert.equal(txt.fontSize, 32);
  assert.throws(
    () => scaledElementGeometry({ id: "t1", type: "text", x: 0, y: 0, width: 40, height: 20, fontSize: 16 }, { width_mm: 20, height_mm: 20 }),
    /等比/,
  );
  assert.throws(() => scaledElementGeometry(rect("r"), { width_mm: 2500 }), /1～2000/);
});

test("validateDrawAiActions enforces step count, material surface limit, and bitmap layer constraints", () => {
  validateDrawAiActions([{ action: "scale_to_mm", width_mm: 80 }, { action: "move_to_layer", layer: "cut" }], rect("v"), false);
  assert.throws(() => validateDrawAiActions([], rect("v"), false), /1～3/);
  assert.throws(() => validateDrawAiActions([{ action: "move_to_layer", layer: "cut" }], bitmap("b"), false));
  assert.throws(() => validateDrawAiActions([{ action: "move_to_layer", layer: "cut" }], rect("v"), true));
  assert.throws(() => validateDrawAiActions([{ action: "cut_frame", offset_mm: 30 }], rect("v"), false), /0\.5～20/);
});

test("AI edit result fits inside the original box, centred", () => {
  assert.deepEqual(fitInsideBox({ x: 0, y: 0, width: 200, height: 100 }, 50, 50), { x: 50, y: 0, width: 100, height: 100 });
  assert.deepEqual(fitInsideBox({ x: 10, y: 10, width: 100, height: 100 }, 0, 5), { x: 10, y: 10, width: 100, height: 100 });
});

test("negation, rewrites and compound sentences are not grabbed by local rules", () => {
  for (const text of ["去掉外框", "把边框改成花边", "不要加粗", "背景弄干净一点再加只猫", "别加外框", "加粗一点，然后加个外框"]) {
    assert.equal(parseDrawAiInstruction(text).action, "ai_edit", text);
  }
  assert.equal(parseDrawAiInstruction("去掉杂点").action, "denoise", "“去掉杂点”仍是本地去杂点");
});

test("export scale stays under the backend pixel limit and transformed bitmaps are restricted", () => {
  assert.equal(vectorExportScale(200, 100), 3);
  assert.ok(vectorExportScale(1600, 400) * 1600 <= 4000, "400 mm 长的矢量导出后不超过 4000 px");
  assert.equal(isTransformedBitmap(bitmap("a")), false);
  assert.equal(isTransformedBitmap(bitmap("b", { crop: { x: 0, y: 0, width: 4, height: 4 } })), true);
  assert.equal(isTransformedBitmap(bitmap("c", { scale: [-1, 1] })), true);
  const sel = resolveDrawAiSelection([bitmap("c", { scale: [-1, 1] })], ["c"]);
  assert.match(sel.actions.thicken, /裁剪或翻转/);
  assert.equal(sel.actions.cut_frame, "", "外框仍可加（走导出图）");
});

test("switching to layered mode puts every existing shape into its default layer", () => {
  const elements = [bitmap("bmp"), rect("vec"), { id: "label", type: "text", containerId: "vec", x: 0, y: 0, width: 1, height: 1 }];
  const { state, count } = assignUnlayeredToDefaultLayers(null, elements);
  assert.equal(count, 2, "绑定文字跟随容器，不单独计");
  assert.deepEqual(state.image.elementIds, ["bmp"]);
  assert.deepEqual(state.engrave.elementIds, ["vec"]);
  const [line] = cutFrameSkeletons([[[0, 0], [10, 0], [10, 5], [0, 5], [0, 0]]], { x: 0, y: 0, width: 40, height: 40 });
  assert.deepEqual([line.width, line.height], [40, 20], "外框线的宽高按点的范围给出");
});

test("G3：表面通用材料时浮条禁用“加切割外框”并说明原因，runCutFrame 不改动现有分层", async () => {
  const fs = await import("node:fs");
  const path = (await import("node:path")).default;
  const { SURFACE_CUT_DISABLED_REASON } = await import("../src/features/draw/drawLayers.js");

  const selBmp = resolveDrawAiSelection([bitmap("bmp")], ["bmp"], { surfaceOnlyMaterial: true });
  assert.equal(selBmp.actions.cut_frame, SURFACE_CUT_DISABLED_REASON, "表面通用材料时位图必须禁用加切割外框并复用标准原因");
  const selVec = resolveDrawAiSelection([rect("vec")], ["vec"], { surfaceOnlyMaterial: true });
  assert.equal(selVec.actions.cut_frame, SURFACE_CUT_DISABLED_REASON, "表面通用材料时矢量必须禁用加切割外框并复用标准原因");

  const hookSrc = fs.readFileSync(
    path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src/components/draw/useDrawSelectionAiEdit.js"),
    "utf8",
  );
  assert.match(hookSrc, /resolveDrawAiSelection\([\s\S]{0,120}surfaceOnlyMaterial/, "useDrawSelectionAiEdit 必须向 resolveDrawAiSelection 传入 surfaceOnlyMaterial");
  assert.doesNotMatch(hookSrc, /if \(cut\.error\) notes\.push\(`外框没放进切割层/, "切割层校验失败时不得先开分层并留下未归层外框");
});

test("G6：frontend/tests 所有 Vite root 必须用 fileURLToPath 转换，不能直接取 URL.pathname", async () => {
  const fs = await import("node:fs");
  const path = (await import("node:path")).default;
  const testsDir = path.dirname(fileURLToPath(import.meta.url));
  const files = fs.readdirSync(testsDir).filter((name) => name.endsWith(".mjs"));
  const bad = [];
  for (const name of files) {
    const content = fs.readFileSync(path.join(testsDir, name), "utf8");
    const lines = content.split(/\r?\n/);
    lines.forEach((line, idx) => {
      if (/root\s*:\s*new URL\(/.test(line) && /\.pathname\b/.test(line)) {
        bad.push(`${name}:${idx + 1}: ${line.trim()}`);
      }
    });
  }
  assert.deepEqual(bad, [], `发现未使用 fileURLToPath 的 Vite root（Windows / 含空格路径会取错）：\n${bad.join("\n")}`);
});

test("选中矢量图形输入复杂指令且未配 draw_text 时，精准提示配置文本模型而非误报位图重绘", () => {
  const vecElement = rect("vec-1", { width: 120, height: 80 });
  const vecSelection = resolveDrawAiSelection([vecElement], ["vec-1"]);
  const bmpElement = bitmap("bmp-1");
  const bmpSelection = resolveDrawAiSelection([bmpElement], ["bmp-1"]);

  const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
  const offStatus = { can_edit: true, registry_revision: 0, draw_image: unbound, draw_edit: unbound, draw_text: unbound };
  assert.equal(shouldParseWithDrawTextModel(offStatus), false);
  assert.throws(() => validatePostParseSelectionAndReadiness(vecSelection, offStatus, false), (err) => {
    assert.match(err.message, /画板文本与微调/);
    assert.doesNotMatch(err.message, /账号与模型|模型设置|账本/);
    return true;
  });
  assert.throws(() => validatePostParseSelectionAndReadiness(bmpSelection, offStatus, false), (err) => {
    assert.match(err.message, /未绑定改图模型/);
    assert.doesNotMatch(err.message, /账号与模型|模型设置|账本/);
    return true;
  });
  assert.throws(() => shouldParseWithDrawTextModel({}), /中止请求/);

  // 2) 只配 draw_image、未配 draw_text 时选中矢量输复杂指令：提示未配置「画板文本与微调」模型，绝不误报位图重绘
  const imageOnlyStatus = {
    can_edit: true,
    registry_revision: 2,
    draw_image: { binding_mode: "registry_ref", readiness: "ready", model: "qwen-image-3.0-pro" },
    draw_edit: { binding_mode: "registry_ref", readiness: "ready", model: "qwen-image-3.0-pro" },
    draw_text: unbound,
  };
  const shouldParseUnconfigured = shouldParseWithDrawTextModel(imageOnlyStatus);
  assert.equal(shouldParseUnconfigured, false);
  assert.throws(
    () => validatePostParseSelectionAndReadiness(vecSelection, imageOnlyStatus, shouldParseUnconfigured),
    (err) => {
      assert.match(err.message, /未配置「画板文本与微调」模型，暂无法解析复杂指令/);
      assert.doesNotMatch(err.message, /位图|图片/);
      return true;
    },
  );

  // 3) 同一单配状态下选中位图：正常通过就绪校验走云端语义重绘（不报错）
  assert.doesNotThrow(() => validatePostParseSelectionAndReadiness(bmpSelection, imageOnlyStatus, shouldParseUnconfigured));

  // 4) draw_text 已配置但停用或失效：shouldParseWithDrawTextModel 立即报错中止，防静默穿透到付费重绘
  assert.throws(
    () =>
      shouldParseWithDrawTextModel({
        ...imageOnlyStatus,
        draw_text: { binding_mode: "registry_ref", readiness: "disabled", reason: "文本模型已停用" },
      }),
    /文本模型已停用/,
  );

  for (const readiness of ["disabled", "invalid"]) {
    const unavailable = { binding_mode: "registry_ref", readiness, reason: "通道不可用" };
    assert.throws(() => shouldParseWithDrawTextModel({ ...imageOnlyStatus, draw_text: unavailable }), /通道不可用/);
    assert.throws(() => validatePostParseSelectionAndReadiness(bmpSelection, {
      ...imageOnlyStatus, draw_edit: unavailable,
    }, false), /通道不可用/);
  }

  // 5) 已配置 draw_text 且已跑完解析判定为 semantic_edit 时，对矢量图形仍如实说明只能对位图云端重绘
  const fullStatus = {
    ...imageOnlyStatus,
    draw_text: { binding_mode: "registry_ref", readiness: "ready", model: "qwen3.8-flash" },
  };
  assert.equal(shouldParseWithDrawTextModel(fullStatus), true);
  assert.throws(
    () => validatePostParseSelectionAndReadiness(vecSelection, fullStatus, true),
    /图片（位图）/,
  );
});
