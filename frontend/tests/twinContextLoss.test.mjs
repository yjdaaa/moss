import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { bindContextLossRecovery } from "../src/twin/stageVisuals.js";

function fakeCanvas() {
  const listeners = new Map();
  return {
    listeners,
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    emit(type, event = {}) {
      for (const fn of [...(listeners.get(type) || [])]) fn(event);
    },
    count(type) {
      return listeners.get(type)?.size || 0;
    },
  };
}

test("WebGL 上下文丢失时 preventDefault，恢复后请求重绘，卸载时解绑监听", () => {
  const canvas = fakeCanvas();
  let prevented = 0;
  let lost = 0;
  let restored = 0;
  const unbind = bindContextLossRecovery(canvas, {
    onLost: () => { lost += 1; },
    onRestored: () => { restored += 1; },
  });
  assert.equal(canvas.count("webglcontextlost"), 1);
  assert.equal(canvas.count("webglcontextrestored"), 1);

  canvas.emit("webglcontextlost", { preventDefault: () => { prevented += 1; } });
  assert.equal(prevented, 1, "不 preventDefault 浏览器不会恢复上下文");
  assert.equal(lost, 1);
  assert.equal(restored, 0);

  canvas.emit("webglcontextrestored");
  assert.equal(restored, 1);

  unbind();
  assert.equal(canvas.count("webglcontextlost"), 0);
  assert.equal(canvas.count("webglcontextrestored"), 0);
  canvas.emit("webglcontextrestored");
  assert.equal(restored, 1, "解绑后不再响应");
});

test("画布缺失时绑定为空操作", () => {
  const unbind = bindContextLossRecovery(null, { onRestored: () => assert.fail("不应触发") });
  assert.equal(typeof unbind, "function");
  unbind();
});

test("TwinStage3D 在恢复回调里标脏阴影并请求渲染，卸载时解绑", () => {
  const source = [
    "../src/features/twin/TwinStage3D.jsx",
    "../src/features/twin/twinStageScene.js",
  ]
    .map((rel) => readFileSync(new URL(rel, import.meta.url), "utf8"))
    .join("\n");
  assert.match(
    source,
    /bindContextLossRecovery\(renderer\.domElement, \{\s*onRestored: \(\) => \{[^}]*ctx\.shadowDirty = true;[^}]*ctx\.requestRender\?\.\(\);/,
  );
  assert.match(source, /unbindContextLoss\(\);/);
});
