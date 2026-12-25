import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";

test("Stepper 边界与解析纯函数：夹紧上下限、处理小数步长、拒绝非法输入", async () => {
  const server = await getViteSsrServer();
  const { clampStepperValue, stepStepperValue } = await server.ssrLoadModule("/src/ui/controls/Inputs.jsx");

  assert.equal(stepStepperValue(10, 1, { min: 4, max: 30, step: 1 }), 11);
  assert.equal(stepStepperValue(30, 1, { min: 4, max: 30, step: 1 }), 30);
  assert.equal(stepStepperValue(4, -1, { min: 4, max: 30, step: 1 }), 4);
  assert.equal(stepStepperValue(0.1, 1, { min: 0, max: 1, step: 0.2 }), 0.3, "小数步长不产生 0.30000000000000004 尾巴");

  assert.equal(clampStepperValue("18", { min: 4, max: 30, step: 1, fallback: 12 }), 18);
  assert.equal(clampStepperValue("999", { min: 4, max: 30, step: 1, fallback: 12 }), 30);
  assert.equal(clampStepperValue("-5", { min: 4, max: 30, step: 1, fallback: 12 }), 4);
  assert.equal(clampStepperValue("  ", { min: 4, max: 30, step: 1, fallback: 12 }), 12);
  assert.equal(clampStepperValue("abc", { min: 4, max: 30, step: 1, fallback: 12 }), 12);
  assert.equal(clampStepperValue("Infinity", { min: 4, max: 30, step: 1, fallback: 12 }), 12);
});

test("Segmented 键盘导航纯函数：左右/上下/Home/End 循环并跳过禁用项", async () => {
  const server = await getViteSsrServer();
  const { nextSegmentedIndex } = await server.ssrLoadModule("/src/ui/controls/Inputs.jsx");

  const opts = [
    { value: "auto", label: "自动" },
    { value: "disabled", label: "禁用", disabled: true },
    { value: "light", label: "浅色" },
    { value: "dark", label: "深色" },
  ];
  assert.equal(nextSegmentedIndex(opts, 0, "ArrowRight"), 2, "跳过禁用项");
  assert.equal(nextSegmentedIndex(opts, 2, "ArrowRight"), 3);
  assert.equal(nextSegmentedIndex(opts, 3, "ArrowRight"), 0, "末尾绕回开头");
  assert.equal(nextSegmentedIndex(opts, 0, "ArrowLeft"), 3, "开头绕回末尾");
  assert.equal(nextSegmentedIndex(opts, 2, "ArrowLeft"), 0, "反向跳过禁用项");
  assert.equal(nextSegmentedIndex(opts, 2, "Home"), 0);
  assert.equal(nextSegmentedIndex(opts, 0, "End"), 3);
  assert.equal(nextSegmentedIndex(opts, 0, "Enter"), -1, "非方向键不接管");
  assert.equal(nextSegmentedIndex([{ value: "a", disabled: true }], 0, "ArrowRight"), -1);
});

test("基础控件 SSR 契约：急停永无禁用、按钮忙碌不丢文案、行不嵌套按钮、输入框错误带 alert", async () => {
  const server = await getViteSsrServer();
  const ui = await server.ssrLoadModule("/src/ui/index.js");

  // 急停永远不能被 disabled 或 busy 禁用，固定带 id="nav-estop" 与 data-estop
  const estopHtml = renderToStaticMarkup(
    React.createElement(ui.EstopButton, { disabled: true, busy: true }),
  );
  assert.match(estopHtml, /id="nav-estop"/);
  assert.match(estopHtml, /data-estop="true"/);
  assert.doesNotMatch(estopHtml, /\bdisabled\b/, "急停按钮不得出现 disabled 属性");
  assert.doesNotMatch(estopHtml, /aria-busy/, "急停按钮不得有忙碌态");

  // Button 忙碌态禁用并保留标签节点（防宽度跳动）
  const busyBtnHtml = renderToStaticMarkup(
    React.createElement(ui.Button, { variant: "pri", busy: true }, "开始雕刻"),
  );
  assert.match(busyBtnHtml, /disabled=""/);
  assert.match(busyBtnHtml, /aria-busy="true"/);
  assert.match(busyBtnHtml, /m-btn-label">开始雕刻</);
  assert.match(busyBtnHtml, /m-btn-spin/);

  // Row 带 Switch 时外层必须是 div，不嵌套 button
  const rowWithSwitch = renderToStaticMarkup(
    React.createElement(ui.Row, {
      title: "自动连接",
      onClick: () => {},
      trailing: React.createElement(ui.Switch, { checked: true, label: "自动连接" }),
    }),
  );
  assert.match(rowWithSwitch, /^<div /);
  assert.match(rowWithSwitch, /role="switch"/);
  assert.match(rowWithSwitch, /aria-checked="true"/);

  // Row 可点击且无 trailing 时渲染为 button
  const rowClickable = renderToStaticMarkup(
    React.createElement(ui.Row, {
      title: "材料",
      value: "椴木 3 mm",
      chevron: true,
      onClick: () => {},
    }),
  );
  assert.match(rowClickable, /^<button /);
  assert.match(rowClickable, /椴木 3 mm/);

  // Stepper 在下限时减号禁用、上限时加号禁用
  const stepMin = renderToStaticMarkup(
    React.createElement(ui.Stepper, { value: 4, min: 4, max: 30, unit: "mm", label: "字号" }),
  );
  assert.match(stepMin, /aria-label="字号：减少" disabled=""/);
  assert.match(stepMin, /4 mm/);

  // Field 错误态、密码态、搜索态
  const fieldErr = renderToStaticMarkup(
    React.createElement(ui.Field, {
      type: "password",
      label: "API 密钥",
      value: "bad",
      error: "密钥格式不对",
    }),
  );
  assert.match(fieldErr, /aria-invalid="true"/);
  assert.match(fieldErr, /role="alert"[^>]*>密钥格式不对</);
  assert.match(fieldErr, /aria-label="显示密码"/);

  // Check 使用真实 checkbox
  const checkHtml = renderToStaticMarkup(
    React.createElement(ui.Check, { checked: false, label: "我已经换了料", error: true }),
  );
  assert.match(checkHtml, /type="checkbox"/);
  assert.match(checkHtml, /aria-invalid="true"/);
  assert.match(checkHtml, /我已经换了料/);

  // Segmented 角色与 roving tabIndex
  const segHtml = renderToStaticMarkup(
    React.createElement(ui.Segmented, {
      value: "dark",
      label: "外观",
      options: [
        { value: "auto", label: "自动" },
        { value: "light", label: "浅色" },
        { value: "dark", label: "深色" },
      ],
    }),
  );
  assert.match(segHtml, /role="radiogroup"/);
  assert.match(segHtml, /role="radio" aria-checked="true" tabIndex="0"[^>]*><span>深色<\/span>/i);
  assert.match(segHtml, /role="radio" aria-checked="false" tabIndex="-1"[^>]*><span>自动<\/span>/i);

  // Disclosure / Warn / ProgressBar / Empty / Spinner / Tile / Swatch / Pill / Chip / Dot
  const miscHtml = renderToStaticMarkup(
    React.createElement(
      "div",
      null,
      React.createElement(ui.Disclosure, { title: "更多选项", defaultOpen: true }, "展开内容"),
      React.createElement(ui.Warn, { tone: "error", title: "报警" }, "碰到限位开关"),
      React.createElement(ui.ProgressBar, { value: 42, label: "雕刻进度" }),
      React.createElement(ui.Empty, { title: "还没有作品", detail: "先写几个字试试" }),
      React.createElement(ui.Spinner, { label: "正在扫描" }),
      React.createElement(ui.Tile, { tone: "blue" }),
      React.createElement(ui.Swatch, { color: "#E9D2A8" }),
      React.createElement(ui.Pill, { tone: "ok", dot: true }, "已连接"),
      React.createElement(ui.Chip, { active: true }, "椴木"),
    ),
  );
  assert.match(miscHtml, /aria-expanded="true"/);
  assert.match(miscHtml, /展开内容/);
  assert.match(miscHtml, /role="alert"/);
  assert.match(miscHtml, /role="progressbar"[^>]*aria-valuenow="42"/);
  assert.match(miscHtml, /m-tile-blue/);
});
