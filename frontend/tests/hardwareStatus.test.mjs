import test from "node:test";
import assert from "node:assert/strict";
import { hardwarePillView } from "../src/state/hardwareStatus.js";

test("顶栏硬件胶囊：显示已连接/未连接状态与时间，尚未连接为中性灰 off 不误用故障红", () => {
  const unprobed = hardwarePillView({ connected: false, summary: "未连接" });
  assert.equal(unprobed.text, "硬件 · 未连接");
  assert.equal(unprobed.tone, "off", "尚未连接应使用中性 off 色调而非红色故障态");
  assert.equal(hardwarePillView(null).online, false);
  assert.equal(hardwarePillView(null).tone, "off");
  const at = new Date(2026, 9, 14, 9, 5, 7).getTime();
  const ok = hardwarePillView({ connected: true, mode: "serial", summary: "x", checkedAt: at });
  assert.equal(ok.online, true);
  assert.equal(ok.tone, "ok");
  assert.equal(ok.text, "硬件 · 已连接");
  assert.match(ok.title, /09:05:07/);
  assert.match(ok.title, /USB 串口/);
  const bad = hardwarePillView({ connected: false, summary: "连接超时", checkedAt: at });
  assert.equal(bad.tone, "bad", "连接失败或掉线才显示红色告警态");
  assert.equal(bad.text, "硬件 · 未连接");
  assert.match(bad.title, /连接超时/);
  const unknown = hardwarePillView({ connected: null, summary: "任务进行中", checkedAt: at });
  assert.equal(unknown.online, false);
  assert.equal(unknown.tone, "warn");
  assert.equal(unknown.text, "硬件 · 状态未知");
  assert.match(unknown.title, /任务进行中/);
});
