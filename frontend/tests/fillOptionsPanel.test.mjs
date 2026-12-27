import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { DEFAULT_FILL_SETTINGS } from "../src/shared/materials/fillOptions.js";

// 2026-11-16：外框切割时显示“切割设置”，填充时显示按速度的扫描偏移表
test("填充与走刀设置面板：切割设置只在外框切割时出现，偏移表随填充出现", async () => {
  const { FillFields } = await ssrLoadModule("/src/shared/engrave/components/FillFields.jsx");
    const render = (props) =>
      renderToStaticMarkup(
        React.createElement(FillFields, { idPrefix: "wb", settings: DEFAULT_FILL_SETTINGS, onChange: () => {}, ...props }),
      );

    const cut = render({ withFill: false, withCut: true });
    assert.match(cut, /id="wb-cut-kerf"/);
    assert.match(cut, /id="wb-cut-tab-mode"/);
    assert.match(cut, /id="wb-cut-lead-in"/);
    assert.match(cut, /id="wb-cut-overcut"/);
    assert.doesNotMatch(cut, /wb-cut-tab-width/, "不加桥位时不显示桥位宽度");
    assert.doesNotMatch(cut, /wb-cut-lead-angle/, "未设引入/引出线时不显示引线角度");
    assert.doesNotMatch(cut, /第 1 行速度/);

    const withLead = render({ withFill: false, withCut: true, settings: { ...DEFAULT_FILL_SETTINGS, leadInMm: "1.5" } });
    assert.match(withLead, /id="wb-cut-lead-angle"/, "开启引入线后显示引线角度");

    const tabbed = render({ withFill: false, withCut: true, settings: { ...DEFAULT_FILL_SETTINGS, tabMode: "count" } });
    assert.match(tabbed, /id="wb-cut-tab-count"/);
    assert.match(tabbed, /id="wb-cut-tab-width"/);
    assert.match(tabbed, /id="wb-cut-tab-skip-inner"/);

    const fill = render({
      withFill: true,
      settings: { ...DEFAULT_FILL_SETTINGS, scanOffsetTable: [{ speed: "1000", offset: "0.1" }] },
    });
    assert.match(fill, /aria-label="第 1 行速度"/);
    assert.match(fill, /value="1000"/);
    assert.match(fill, /添加按速度偏移行/);
    assert.doesNotMatch(fill, /wb-cut-kerf/, "雕刻不显示切割设置");

    const unidirFill = render({
      withFill: true,
      settings: { ...DEFAULT_FILL_SETTINGS, bidirectional: false, scanOffsetMm: "0.2", scanOffsetTable: [{ speed: "1000", offset: "0.1" }] },
    });
    assert.doesNotMatch(unidirFill, /wb-fill-offset|第 1 行速度|偏移/, "单向扫描时不显示双向扫描偏移与速度表");
});

test("填充面板：沿轮廓填只留用得上的设置，自动选最快照常显示扫描设置", async () => {
  const { FillFields } = await ssrLoadModule("/src/shared/engrave/components/FillFields.jsx");
  const render = (props) =>
    renderToStaticMarkup(
      React.createElement(FillFields, { idPrefix: "wb", withFill: true, onChange: () => {}, ...props }),
    );
  const scanIds = ["fill-angle", "fill-bidirectional", "fill-offset", "fill-cross", "fill-overscan-auto", "fill-accel"];

  const contour = render({ settings: { ...DEFAULT_FILL_SETTINGS, grouping: "contour" } });
  for (const name of scanIds) assert.doesNotMatch(contour, new RegExp(`id="wb-${name}"`), name);
  assert.doesNotMatch(contour, /过扫描|双向|交叉排线/);
  assert.match(contour, /id="wb-fill-grouping"/);
  assert.match(contour, /id="wb-path-corners"/);
  assert.match(contour, /id="wb-path-overlaps"/);
  assert.match(contour, /一次填完.*自动最快.*aria-checked="true"[^>]*><span>沿轮廓<\/span>.*逐块填/s);

  const auto = render({ settings: { ...DEFAULT_FILL_SETTINGS, grouping: "auto" } });
  for (const name of scanIds) assert.match(auto, new RegExp(`id="wb-${name}"`), name);

  // 位图逐行扫描不看填法：上次选了沿轮廓填也照常显示扫描设置
  const scanOnly = render({ settings: { ...DEFAULT_FILL_SETTINGS, grouping: "contour" }, scanOnly: true });
  assert.match(scanOnly, /id="wb-fill-offset"/);
  assert.match(scanOnly, /id="wb-fill-overscan-auto"/);
});
