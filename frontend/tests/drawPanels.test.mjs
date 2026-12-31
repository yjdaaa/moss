import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { SendConfirmDialog } = await ssrLoadModule("/src/features/draw/SendConfirmDialog.jsx");
const { drawOriginKind, drawSizeText, drawTimeText } = await ssrLoadModule("/src/features/draw/drawFormat.js");
const { buildMakeConfirmDialogOptions } = await ssrLoadModule("/src/engrave/makeConfirmPrompt.js");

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

test("画板开刻确认：与开刻弹层共用 .m-dlg 壳与七项字段顺序，数字不带多余小数", () => {
  const html = confirm();
  assert.match(html, /class="m-dlg m-raised"/, "画板确认框应复用统一 .m-dlg.m-raised 样式");
  assert.match(html, /class="m-dlg-ic m-dlg-ic-warn"/, "标题左侧应带警示图标");
  assert.equal((html.match(/class="[^"]*m-dlg-close[^"]*"/g) || []).length, 1, "顶部只留一个关闭入口");
  const text = html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(text, /开始雕刻？.*刻什么 画板图案.*材料 椴木 3 mm.*大小 117\.8 × 54 mm.*时间 约 29 秒.*功率和速度 42% · 1800 mm\/min · 1 遍.*激光头位置 正中间.*目标设备 192\.0\.2\.10:23/);
  assert.match(text, /戴好护目镜/);
  assert.doesNotMatch(text, /作业摘要|策略|流式|脱机/);
  assert.doesNotMatch(submit(html), /disabled/);
});

test("开刻确认字段矩阵：单图层文字/照片、多图层画板、G 码、重复发送、空跑、未知尺寸与未冻结 SHA", () => {
  const expectOrder = ["刻什么", "材料", "大小", "时间", "功率和速度", "激光头位置", "目标设备"];
  const textOpts = buildMakeConfirmDialogOptions({
    workflow: { source_type: "text", input: { text: "山野咖啡馆" }, artifacts: { origin: "center", width_mm: 60, height_mm: 20, actual_params: { laser_max_power: 450, power_scale: 1000, feed_rate: 1800, passes: 1 } } },
    material: "椴木",
    thickness: "3",
    targetLabel: "192.0.2.10:23",
    timeEstimate: { estimated_seconds: 90 },
  });
  assert.deepEqual(textOpts.items.map((x) => x.label), expectOrder);
  assert.equal(textOpts.items[0].value, "文字“山野咖啡馆”");
  assert.equal(textOpts.items[5].origin, "center");

  const imgOpts = buildMakeConfirmDialogOptions({
    workflow: { source_type: "image", input: { image_file: "uploads/1735300000_abcdef_cat.png" }, artifacts: { origin: "center" } },
    material: "椴木",
    thickness: "3",
    targetLabel: "192.0.2.10:23",
  });
  assert.deepEqual(imgOpts.items.map((x) => x.label), expectOrder);
  assert.equal(imgOpts.items[0].value, "照片“cat.png”");
  assert.equal(imgOpts.items[2].value, "未知");
  assert.equal(imgOpts.items[3].value, "未知");

  const gcodeOpts = buildMakeConfirmDialogOptions({
    workflow: { source_type: "gcode", input: { gcode_file: "uploads/1735300000_abcdef_sign.gcode" }, artifacts: {} },
    material: "椴木",
    thickness: "3",
    targetLabel: "192.0.2.10:23",
    dryRunStatus: { enabled: true },
  });
  assert.deepEqual(gcodeOpts.items.map((x) => x.label), expectOrder);
  assert.equal(gcodeOpts.items[0].value, "G 码“sign.gcode”");
  assert.equal(gcodeOpts.items[4].value, "按文件内参数");
  assert.equal(gcodeOpts.items[5].value, "按文件里的起点（X0 Y0）");
  assert.equal(gcodeOpts.items[5].origin, undefined);
  assert.equal(gcodeOpts.title, "开始空跑？");
  assert.equal(gcodeOpts.confirmText, "确认空跑");

  const unknownShaOpts = buildMakeConfirmDialogOptions({
    workflow: { source_type: "text", input: { text: "测试" }, artifacts: { gcode_sha256: "", gcode_materializing: true } },
    lastSentSha256: "a".repeat(64),
  });
  assert.equal(unknownShaOpts.repeatUnknown, true);
  assert.match(unknownShaOpts.warning.text, /无法比对是否与上次相同/);

  // 画板多图层：保留 6 项主顺序 + #job-summary-layers 附加区
  const layeredHtml = confirm({
    workflow: {
      source_type: "draw",
      artifacts: {
        origin: "center",
        layers: [
          { kind: "engrave", power: 450, feed_rate: 1600, passes: 1, air: false },
          { kind: "cut", power: 850, feed_rate: 360, passes: 2, air: true, air_command: "M8" },
        ],
      },
    },
  });
  assert.match(layeredHtml, /id="job-summary-layers"/);
  assert.match(layeredHtml, /class="m-row is-cut"/);
  assert.doesNotMatch(layeredHtml, />功率和速度</);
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
