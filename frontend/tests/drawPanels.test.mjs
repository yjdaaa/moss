import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { SendConfirmDialog } = await ssrLoadModule("/src/components/draw/SendConfirmDialog.jsx");
const { drawOriginKind, drawSizeText, drawTimeText } = await ssrLoadModule("/src/features/draw/drawFormat.js");

const confirm = (props = {}) => renderToStaticMarkup(React.createElement(SendConfirmDialog, {
  workflow: { artifacts: { origin: "center", actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 } } },
  summary: { material: "椴木", thickness_mm: 3, actual_width_mm: 117.76, actual_height_mm: 53.98, estimated_seconds: 29.4 },
  target: "192.0.2.10:23",
  sendAllowed: true,
  safetyWarning: "",
  controllerOverride: null,
  onCancel() {},
  onConfirm() {},
  ...props,
}));
const submit = (html) => /<button(?=[^>]*id="send-confirm-submit-btn")[^>]*>/.exec(html)[0];

test("画板开刻确认：清单与写字、照片一致，数字不带多余小数", () => {
  const text = confirm().replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(text, /开始雕刻？.*材料 椴木 3 mm.*大小 117\.8 × 54 mm.*预计时间 约 29 秒.*功率和速度 42% · 1800 mm\/min · 1 遍.*激光头位置 正中间.*目标设备 192\.0\.2\.10:23/);
  assert.match(text, /戴好护目镜/);
  assert.doesNotMatch(text, /作业摘要|策略|流式|脱机/);
  assert.doesNotMatch(submit(confirm()), /disabled/);
});

test("画板开刻确认：重复刻必须勾选，说不准有没有刻过时换一种说法", () => {
  const repeat = confirm({ requireMovedAck: true });
  assert.match(repeat, /相同内容再次雕刻？/);
  assert.match(repeat, /这份刚刻过。我已经换了料，或挪了位置/);
  assert.match(submit(repeat), /disabled/);
  assert.doesNotMatch(submit(confirm({ requireMovedAck: true, movedAcknowledged: true })), /disabled/);
  assert.match(confirm({ requireMovedAck: true, startUncertain: true }), /上次可能已经刻过/);
});

test("画板开刻确认：不满足条件时按钮不能点", () => {
  for (const props of [{ target: "" }, { sendAllowed: false }, { busy: true }]) assert.match(submit(confirm(props)), /disabled/);
});

test("画板开刻确认：对位、最近厚度、气泵、发送回执提醒一条不少，SD 卡只在能用时出现", () => {
  const html = confirm({
    workflow: { registration: { rotation_deg: 1 }, artifacts: { origin: "center", air_assist_notice: "文件含气泵指令 M8" } },
    summary: { match_type: "nearest_thickness", thickness_mm: 3, matched_thickness_mm: 1.5, warnings: ["注意看火"] },
    safetyWarning: "软限位没开",
    sendWarnings: ["回执提醒"],
    controllerOverride: { feed: 100, rapid: 100, spindle: 120 },
  });
  assert.match(html, /data-origin="point2"/, "对位结果从第 2 个标记开始，不再写正中间");
  for (const text of ["第 2 个对位标记", "请求厚度 3 mm", "参数厚度 1.5 mm", "注意看火", "文件含气泵指令 M8", "软限位没开", "回执提醒", "功率倍率为 120%"]) {
    assert.ok(html.includes(text), text);
  }
  assert.match(confirm({ sdAvailable: true }), /id="draw-confirm-sd"/);
  assert.doesNotMatch(confirm({ sdAvailable: false }), /SD 卡/);
});

test("画板数字：尺寸最多一位小数，时间按整秒或分秒，读不到就空着", () => {
  assert.equal(drawSizeText(null, { actual_width_mm: 117.76, actual_height_mm: 54 }), "117.8 × 54 mm");
  assert.equal(drawSizeText({ artifacts: {} }, null), "");
  assert.equal(drawTimeText(null, { estimated_seconds: 80.2 }), "约 1 分 20 秒");
  assert.equal(drawTimeText({ artifacts: {} }, null), "");
  assert.equal(drawOriginKind({ registration: {}, artifacts: { origin: "center" } }, "lower_left"), "point2");
  assert.equal(drawOriginKind(null, "lower_left"), "lower_left");
});
