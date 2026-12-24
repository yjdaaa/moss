import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PHONE_QUERY, PHONE_SHORT_QUERY } from "../src/phoneLayout.js";
import { DRAW_PAN_HINT_TOUCH, drawToolHint } from "../src/drawToolHints.js";
import { announceEstopPressed, estopPressCount, onEstopPressed } from "../src/estopBus.js";

test("手机布局的媒体条件在脚本与样式里一致", () => {
  const css = readFileSync(new URL("../src/styles/19-phone.css", import.meta.url), "utf8");
  assert.ok(css.includes(`@media ${PHONE_QUERY} {`));
  assert.ok(css.includes(`@media ${PHONE_SHORT_QUERY} {`));
});

test("触屏画板提示不出现滚轮、空格和键盘按键", () => {
  assert.equal(drawToolHint(null, [], { touch: true }), DRAW_PAN_HINT_TOUCH);
  const text = { id: "t", type: "text" };
  const image = { id: "i", type: "image" };
  const states = [
    ...["selection", "hand", "rectangle", "diamond", "ellipse", "line", "arrow", "freedraw", "text", "image", "eraser", "frame", "laser"].map((type) => [{ activeTool: { type } }]),
    [{ multiElement: {} }], [{ editingTextElement: {} }], [{ croppingElementId: "i" }], [{ isRotating: true }],
    [{ isResizing: true, selectedElementIds: { i: true } }, [image]],
    [{ selectedElementIds: { t: true } }, [text]], [{ selectedElementIds: { i: true } }, [image]],
  ];
  for (const [state, elements = []] of states) {
    assert.doesNotMatch(drawToolHint(state, elements, { touch: true }), /滚轮|空格|Shift|Ctrl|Alt|Esc|回车|单击|⌘/, JSON.stringify(state));
  }
});

test("急停按下的广播：计数递增并通知订阅者，退订后不再收到", () => {
  const target = new EventTarget();
  let calls = 0;
  const off = onEstopPressed(() => { calls += 1; }, target);
  const before = estopPressCount();
  announceEstopPressed(target);
  off();
  announceEstopPressed(target);
  assert.equal(calls, 1);
  assert.equal(estopPressCount(), before + 2);
});
