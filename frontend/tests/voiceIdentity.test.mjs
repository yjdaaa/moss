import assert from "node:assert/strict";
import test from "node:test";
import { builtinDeviceView, removeDeviceConfirmText } from "../src/voiceState/devices.js";

test("冲突设备提示重新登记或 USB 绑定，仍能移除", () => {
  const conflict = builtinDeviceView({ status: "pending", identity_conflict: true });
  assert.match(conflict.conflictHint, /同一编号有两台设备在争用/);
  assert.equal(conflict.canRemove, true);
  assert.equal(builtinDeviceView({ status: "pending" }).conflictHint, "");
});

test("已撤销的冲突设备可移除，重连必须手动允许", () => {
  const device = { status: "revoked", identity_conflict: true };
  assert.equal(builtinDeviceView(device).canRemove, true);
  assert.equal(builtinDeviceView({ status: "revoked" }).canRemove, false);
  for (const status of ["pending", "revoked"]) {
    const text = removeDeviceConfirmText({ ...device, status }, true);
    assert.match(text, /手动允许/);
    assert.doesNotMatch(text, /直接放行/);
  }
});

test("P4 冲突提示先排除冒用设备，不提供 USB 自动绑定", () => {
  for (const model of ["ESP32-P4", "esp32p4", "esp32-p4-function-ev-board"]) {
    const view = builtinDeviceView({ model, identity_conflict: true });
    assert.match(view.conflictHint, /冒用设备移出网络/);
    assert.doesNotMatch(view.conflictHint, /USB/);
  }
});
