import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  clampSliderInputValue,
  classifyTouchGesture,
  isAtRecommended,
  markerEdgeAlign,
  resolveRecipeRecommendations,
  sliderPercent,
  snapSliderValue,
  valueFromClientX,
} from "../src/features/materials/recipeSliderLogic.js";

test("粗滑杆吸附：指针拖动在功率 ±2 / 速度 ±150 内吸附，超出范围或键盘调节绝不吸附", () => {
  // 功率：推荐 42%，±2 吸附
  assert.equal(snapSliderValue(40, { recommended: 42, snapRadius: 2, pointerActive: true, min: 1, max: 100 }), 42);
  assert.equal(snapSliderValue(44, { recommended: 42, snapRadius: 2, pointerActive: true, min: 1, max: 100 }), 42);
  assert.equal(snapSliderValue(39, { recommended: 42, snapRadius: 2, pointerActive: true, min: 1, max: 100 }), 39);
  assert.equal(snapSliderValue(45, { recommended: 42, snapRadius: 2, pointerActive: true, min: 1, max: 100 }), 45);

  // 速度：推荐 1800，±150 吸附
  assert.equal(snapSliderValue(1650, { recommended: 1800, snapRadius: 150, pointerActive: true, min: 100, max: 6000 }), 1800);
  assert.equal(snapSliderValue(1950, { recommended: 1800, snapRadius: 150, pointerActive: true, min: 100, max: 6000 }), 1800);
  assert.equal(snapSliderValue(1600, { recommended: 1800, snapRadius: 150, pointerActive: true, min: 100, max: 6000 }), 1600);
  assert.equal(snapSliderValue(2000, { recommended: 1800, snapRadius: 150, pointerActive: true, min: 100, max: 6000 }), 2000);

  // 键盘与读屏（pointerActive = false）：逐格调不受吸附影响
  assert.equal(snapSliderValue(41, { recommended: 42, snapRadius: 2, pointerActive: false, min: 1, max: 100 }), 41);
  assert.equal(snapSliderValue(43, { recommended: 42, snapRadius: 2, pointerActive: false, min: 1, max: 100 }), 43);
  assert.equal(snapSliderValue(1750, { recommended: 1800, snapRadius: 150, pointerActive: false, min: 100, max: 6000 }), 1750);

  // 无推荐值或推荐值超范围不吸附
  assert.equal(snapSliderValue(42, { recommended: null, snapRadius: 2, pointerActive: true, min: 1, max: 100 }), 42);
  assert.equal(snapSliderValue(5950, { recommended: 7000, snapRadius: 150, pointerActive: true, min: 100, max: 6000 }), 5950);
});

test("粗滑杆超范围：轨道百分比与原生输入夹紧到端点，触屏手势锁区分竖滑与横拖", () => {
  assert.equal(clampSliderInputValue(8500, 100, 6000), 6000);
  assert.equal(clampSliderInputValue(40, 100, 6000), 100);
  assert.equal(sliderPercent(8500, 100, 6000), 100);
  assert.equal(sliderPercent(40, 100, 6000), 0);

  // 触屏手势：竖向或斜竖向一律让页面滚，明确横向才拖滑杆
  assert.equal(classifyTouchGesture(3, 4), "pending");
  assert.equal(classifyTouchGesture(0, 18), "scroll");
  assert.equal(classifyTouchGesture(10, 14), "scroll");
  assert.equal(classifyTouchGesture(12, 12), "scroll");
  assert.equal(classifyTouchGesture(20, 6), "slide");
  assert.equal(classifyTouchGesture(-18, 4), "slide");

  // 水平坐标映射与步长对齐
  const rect = { left: 100, width: 200 };
  assert.equal(valueFromClientX(100, rect, { min: 1, max: 100, step: 1 }), 1);
  assert.equal(valueFromClientX(300, rect, { min: 1, max: 100, step: 1 }), 100);
  assert.equal(valueFromClientX(200, rect, { min: 100, max: 6000, step: 50 }), 3050);

  assert.equal(isAtRecommended(42, 42), true);
  assert.equal(isAtRecommended(77.7, 77.7), true);
  assert.equal(isAtRecommended(43, 42), false);
  assert.equal(isAtRecommended(42, null), false);

  assert.equal(markerEdgeAlign(8), "start");
  assert.equal(markerEdgeAlign(50), "center");
  assert.equal(markerEdgeAlign(92), "end");
});

test("配方推荐值真实来源解析：区分机器实测与通用推荐，未试过/借用/未就绪不编推荐值", () => {
  const materials = {
    椴木: {
      aliases: ["木牌"],
      thicknesses: {
        3: {
          engrave: {
            raster: { laser_max_power: 500, feed_rate: 1800, passes: 1 },
            outline: { laser_max_power: 420, feed_rate: 2000, passes: 1 },
          },
        },
      },
    },
    松木: {
      aliases: [],
      thicknesses: {
        3: {
          engrave: {
            raster: {
              laser_max_power: 400,
              feed_rate: 1500,
              passes: 1,
              notes: "借用「椴木」参考参数，还没试过",
            },
          },
        },
      },
    },
  };
  const machine = {
    id: "m-1",
    display_name: "客厅 10W",
    materials: {
      "椴木|3|raster": { laser_max_power: 460, feed_rate: 2100, passes: 1 },
    },
  };

  // 有机器实测时，默认与“只给这台机器”取机器实测，选“所有机器都用”切到通用库真实推荐
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "raster",
      registeredMachine: machine,
      saveTarget: "",
    }),
    { power: 46, feedRate: 2100, source: "machine" },
  );
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "raster",
      registeredMachine: machine,
      saveTarget: "library",
    }),
    { power: 50, feedRate: 1800, source: "library" },
  );

  // 照片未单独实测但光栅有实测：沿用光栅实测
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "photo",
      registeredMachine: machine,
    }),
    { power: 46, feedRate: 2100, source: "machine_fallback" },
  );

  // 未存过的用途（cut）：不编推荐值
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "cut",
      registeredMachine: machine,
    }),
    { power: null, feedRate: null, source: null },
  );

  // 借用且标明“还没试过”：不标推荐值
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "松木",
      thicknessKey: "3",
      mode: "raster",
      registeredMachine: null,
    }),
    { power: null, feedRate: null, source: null },
  );

  // 材料库未就绪：不标推荐值
  assert.deepEqual(
    resolveRecipeRecommendations({
      materials,
      materialName: "椴木",
      thicknessKey: "3",
      mode: "raster",
      libraryReady: false,
    }),
    { power: null, feedRate: null, source: null },
  );
});

test("RecipeSlider SSR：超范围速度照实显示、无推荐时不显示推荐标记、保留原生 range 与 data-testid", async () => {
  const server = await getViteSsrServer();
  const { RecipeSlider } = await server.ssrLoadModule("/src/features/materials/RecipeSlider.jsx");

  const overHtml = renderToStaticMarkup(
    React.createElement(RecipeSlider, {
      label: "速度",
      min: 100,
      max: 6000,
      step: 50,
      value: 7800,
      unit: "mm/min",
      recommended: 1800,
      "data-testid": "recipe-speed-range",
    }),
  );
  assert.match(overHtml, /type="range"/);
  assert.match(overHtml, /data-testid="recipe-speed-range"/);
  assert.match(overHtml, /value="6000"/, "原生 range 轨道夹紧到 max");
  assert.match(overHtml, /<span>7800<\/span><small[^>]*> mm\/min<\/small>/, "显示数值必须照实显示 7800 mm/min");
  assert.match(overHtml, /推荐 1800/);

  const noRecHtml = renderToStaticMarkup(
    React.createElement(RecipeSlider, {
      label: "功率",
      min: 1,
      max: 100,
      step: 1,
      value: 77.7,
      unit: "%",
      recommended: null,
      "data-testid": "recipe-power-range",
    }),
  );
  assert.doesNotMatch(noRecHtml, /data-slider-rec-marker/, "没有推荐值时不渲染推荐刻度");
  assert.match(noRecHtml, /<span>77\.7<\/span><small[^>]*>%<\/small>/, "百分比紧贴数字，不插空格");
});
