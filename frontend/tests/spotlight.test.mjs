import test from "node:test";
import assert from "node:assert/strict";
import { installCardSpotlight } from "../src/spotlight.js";

test("installCardSpotlight rounds coordinates, deduplicates identical frames, and skips work while scrolling", () => {
  const listeners = new Map();
  const props = new Map();
  let rectCalls = 0;

  const card = {
    getBoundingClientRect() {
      rectCalls += 1;
      return { left: 100.2, top: 50.4 };
    },
    style: {
      setProperty(key, val) {
        props.set(key, val);
      },
    },
  };
  const target = {
    closest(sel) {
      return sel === ".hud-card" ? card : null;
    },
  };
  const doc = {
    documentElement: { dataset: {} },
    addEventListener(type, fn) {
      listeners.set(type, fn);
    },
    removeEventListener(type) {
      listeners.delete(type);
    },
  };

  const origRaf = globalThis.requestAnimationFrame;
  const origCancel = globalThis.cancelAnimationFrame;
  let queued = null;
  globalThis.requestAnimationFrame = (cb) => {
    queued = cb;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {
    queued = null;
  };

  try {
    const dispose = installCardSpotlight(doc);
    const onMove = listeners.get("pointermove");
    assert.equal(typeof onMove, "function");

    // 首次移动：写入取整后的像素坐标
    onMove({ target, clientX: 220.6, clientY: 130.1 });
    assert.equal(typeof queued, "function");
    queued();
    assert.equal(props.get("--mx"), "120px");
    assert.equal(props.get("--my"), "80px");
    assert.equal(rectCalls, 1);

    // 亚像素抖动取整后不变：不重复调用 setProperty
    props.clear();
    onMove({ target, clientX: 220.4, clientY: 130.3 });
    queued();
    assert.equal(props.size, 0, "取整后坐标未变时不应重复触发自定义属性更新");

    // 滚动期间（data-scrolling="true"）：不排队 rAF、不读布局也不写属性
    queued = null;
    const prevRectCalls = rectCalls;
    doc.documentElement.dataset.scrolling = "true";
    onMove({ target, clientX: 360, clientY: 240 });
    assert.equal(queued, null, "滚动期间不应调度聚光 rAF");
    assert.equal(rectCalls, prevRectCalls, "滚动期间不应读取 getBoundingClientRect");

    // 停止滚动后恢复更新
    delete doc.documentElement.dataset.scrolling;
    onMove({ target, clientX: 360.2, clientY: 240.4 });
    queued();
    assert.equal(props.get("--mx"), "260px");
    assert.equal(props.get("--my"), "190px");

    dispose();
    assert.equal(listeners.has("pointermove"), false);
  } finally {
    globalThis.requestAnimationFrame = origRaf;
    globalThis.cancelAnimationFrame = origCancel;
  }
});
