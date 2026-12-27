import test from "node:test";
import assert from "node:assert/strict";
import { DRAW_PAN_HINT, drawToolHint } from "../src/features/draw/drawToolHints.js";

const tool = (type, extra = {}) => ({ activeTool: { type }, selectedElementIds: {}, ...extra });

test("画板操作提示按当前工具切换，选择工具默认提示移动画布", () => {
  assert.equal(drawToolHint(null), DRAW_PAN_HINT);
  assert.equal(drawToolHint(tool("selection")), DRAW_PAN_HINT);
  const hints = ["hand", "line", "arrow", "rectangle", "ellipse", "diamond", "freedraw", "text", "eraser", "image", "embeddable"]
    .map((type) => drawToolHint(tool(type)));
  assert.equal(new Set([...hints, DRAW_PAN_HINT]).size, hints.length + 1, "每种工具各有自己的提示");
  assert.equal(drawToolHint(tool("embeddable")), "拖动框选区域以嵌入网页内容");
  assert.equal(drawToolHint(tool("magicframe")), DRAW_PAN_HINT, "未列出的工具回到移动画布提示");
});

test("画线未完成、编辑文字、裁剪与缩放旋转时优先提示如何完成", () => {
  assert.match(drawToolHint(tool("line", { multiElement: {} })), /Esc 或回车完成/);
  assert.match(drawToolHint(tool("selection", { editingTextElement: {} })), /完成文字/);
  assert.match(drawToolHint(tool("selection", { croppingElementId: "i" })), /裁剪/);
  assert.match(drawToolHint(tool("selection", { isRotating: true })), /旋转/);
  const elements = [{ id: "i", type: "image" }, { id: "r", type: "rectangle" }, { id: "t", type: "text" }];
  const pick = (id, extra) => drawToolHint(tool("selection", { selectedElementIds: { [id]: true }, ...extra }), elements);
  assert.match(pick("i", { isResizing: true }), /自由拉伸/, "图片缩放时 Shift 是解除比例");
  assert.match(pick("r", { isResizing: true }), /保持比例/);
  assert.match(pick("t"), /编辑文字/);
  assert.equal(pick("r"), DRAW_PAN_HINT);
});
