import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { resolvePhoneLayout } from "../src/shared/lib/phoneLayout.js";
import { DRAW_PAN_HINT_TOUCH, drawToolHint } from "../src/features/draw/drawToolHints.js";
import { announceEstopPressed, estopPressCount, onEstopPressed } from "../src/shared/job/estopBus.js";

test("手机布局只有一处判断：触屏加尺寸，横屏手机跨过 900 宽也算手机", () => {
  const of = (touch, width, height) => {
    const { phone, handset, landscape } = resolvePhoneLayout({ touch, width, height });
    return [phone && "phone", handset && "handset", landscape && "landscape"].filter(Boolean).join("+");
  };
  assert.equal(of(true, 390, 844), "phone+handset");
  for (const [w, h] of [[640, 360], [844, 390], [915, 364], [960, 400], [1010, 412]]) {
    assert.equal(of(true, w, h), "phone+handset+landscape", `${w}×${h}`);
  }
  assert.equal(of(true, 411, 400), "phone+handset", "竖屏弹出键盘不算横放");
  assert.equal(of(true, 820, 1180), "phone", "竖放平板用底部导航，但不按手机收窄");
  assert.equal(of(true, 1180, 820), "", "横放平板用电脑布局");
  assert.equal(of(false, 390, 844), "", "电脑窗口拉窄不算手机");
  assert.equal(of(false, 1366, 480), "", "触屏笔记本主指针是鼠标");
});

test("样式不另写触屏加尺寸的条件", () => {
  const files = [fileURLToPath(new URL("../src/styles/19-phone.css", import.meta.url))];
  const uiDir = fileURLToPath(new URL("../src/ui", import.meta.url));
  const walkCss = (dir) => {
    if (!existsSync(dir)) return;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walkCss(full);
      else if (entry.isFile() && entry.name.endsWith(".css")) files.push(full);
    }
  };
  walkCss(uiDir);
  for (const file of files) {
    const css = readFileSync(file, "utf8");
    assert.doesNotMatch(css, /@media[^{]*pointer:\s*coarse[^{]*(width|height)/, `${file} 不得写触屏加尺寸媒体查询，改认 html.is-phone`);
  }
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
