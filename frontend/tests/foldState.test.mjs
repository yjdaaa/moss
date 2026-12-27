import test from "node:test";
import assert from "node:assert/strict";
import { readFoldOpen, writeFoldOpen } from "../src/shared/lib/foldState.js";

function memory() {
  const map = new Map();
  return { getItem: (k) => (map.has(k) ? map.get(k) : null), setItem: (k, v) => map.set(k, String(v)) };
}

test("折叠状态按 id 记住，未记录时用默认值", () => {
  const storage = memory();
  assert.equal(readFoldOpen("wb-link", true, storage), true);
  assert.equal(readFoldOpen("twin-timeline", true, storage), true);
  assert.equal(readFoldOpen("settings-port", false, storage), false);
  writeFoldOpen("wb-link", false, storage);
  writeFoldOpen("twin-timeline", false, storage);
  assert.equal(readFoldOpen("wb-link", true, storage), false);
  assert.equal(readFoldOpen("twin-timeline", true, storage), false);
  writeFoldOpen("wb-link", true, storage);
  writeFoldOpen("twin-timeline", true, storage);
  assert.equal(readFoldOpen("wb-link", false, storage), true);
  assert.equal(readFoldOpen("twin-timeline", false, storage), true);
});

test("存储不可用时不抛错，退回默认值", () => {
  const broken = { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("denied"); } };
  assert.equal(readFoldOpen("x", true, broken), true);
  assert.doesNotThrow(() => writeFoldOpen("x", false, broken));
});

test("站点数据被禁用：读取 globalThis.localStorage 本身抛 SecurityError 时退回默认值，不让页面崩掉", () => {
  const prev = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    get() {
      throw new DOMException("denied", "SecurityError");
    },
  });
  try {
    assert.equal(readFoldOpen("x", true), true);
    assert.equal(readFoldOpen("x", false), false);
    assert.doesNotThrow(() => writeFoldOpen("x", true));
  } finally {
    if (prev) Object.defineProperty(globalThis, "localStorage", prev);
    else delete globalThis.localStorage;
  }
});
