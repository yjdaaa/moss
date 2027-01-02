import assert from "node:assert/strict";
import test from "node:test";
import { builtinDeviceView } from "../src/voiceState/devices.js";

test("冲突设备提示重新登记或 USB 绑定，仍能移除", () => {
  const conflict = builtinDeviceView({ status: "pending", identity_conflict: true });
  assert.match(conflict.conflictHint, /同一编号有两台设备在争用/);
  assert.equal(conflict.canRemove, true);
  assert.equal(builtinDeviceView({ status: "pending" }).conflictHint, "");
});
