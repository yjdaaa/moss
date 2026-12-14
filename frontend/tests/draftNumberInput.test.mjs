import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

/**
 * 轻量 React 函数组件状态测试运行器（支持 render 期同步 setState 重试），
 * 直接驱动真实的 `DraftNumberInput` 组件验证输入草稿、清空为 NaN、外部值变化覆盖与失焦归一化。
 */
function createFunctionComponentDriver(Component) {
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  let dirtyDuringRender = false;
  let cursor = 0;

  const dispatcher = {
    useState(initial) {
      const idx = cursor++;
      if (!(idx in slots)) {
        slots[idx] = typeof initial === "function" ? initial() : initial;
      }
      const setState = (updater) => {
        const prev = slots[idx];
        const next = typeof updater === "function" ? updater(prev) : updater;
        if (!Object.is(prev, next)) {
          slots[idx] = next;
          dirtyDuringRender = true;
        }
      };
      return [slots[idx], setState];
    },
  };

  function render(props) {
    const prevDispatcher = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    try {
      let element = null;
      for (let guard = 0; guard < 8; guard += 1) {
        dirtyDuringRender = false;
        cursor = 0;
        element = Component(props);
        if (!dirtyDuringRender) return element;
      }
      throw new Error("DraftNumberInput exceeded synchronous re-render limit");
    } finally {
      internals.ReactCurrentDispatcher.current = prevDispatcher;
    }
  }

  return { render };
}

test("DraftNumberInput：输入草稿保留小数点、清空上报 NaN 不回弹 0、外部值变化丢弃旧草稿、失焦归一化", async () => {
  const server = await createServer({
    root: fileURLToPath(new URL("../", import.meta.url)),
    logLevel: "silent",
    server: { middlewareMode: true },
  });
  try {
    const { DraftNumberInput } = await server.ssrLoadModule("/src/components/DraftNumberInput.jsx");
    const { extractDryRun, LaserBenchSection } = await server.ssrLoadModule("/src/components/LaserBenchSection.jsx");

    // 1. SSR 初始静态渲染
    const initialHtml = renderToStaticMarkup(
      React.createElement(DraftNumberInput, { id: "power-in", value: 40, onChangeValue: () => {} }),
    );
    assert.match(initialHtml, /type="number"/);
    assert.match(initialHtml, /value="40"/);

    // 2. 交互状态机：输入数字与尾随小数点
    const driver = createFunctionComponentDriver(DraftNumberInput);
    let parentValue = 40;
    const emitted = [];
    const onChangeValue = (next) => {
      emitted.push(next);
      parentValue = next;
    };

    let el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "40");

    // 输入 "12." 时数值为 12，父组件回传 value=12 时不得抹掉正在输入的尾随小数点
    el.props.onChange({ target: { value: "12." } });
    assert.equal(emitted.at(-1), 12);
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "12.", "同数值草稿应保留正在输入的小数点");

    // 继续输入 "12.5"
    el.props.onChange({ target: { value: "12.5" } });
    assert.equal(emitted.at(-1), 12.5);
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "12.5");

    // 3. 退格清空为 "" 或仅剩负号 "-"：上报 NaN，界面保持空串/负号而非回弹 "0"
    el.props.onChange({ target: { value: "" } });
    assert.ok(Number.isNaN(emitted.at(-1)), "清空输入须上报 NaN");
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "", "父组件收到 NaN 后输入框保持空白，不回弹 0");

    el.props.onChange({ target: { value: "-" } });
    assert.ok(Number.isNaN(emitted.at(-1)), "单输负号须上报 NaN");
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "-", "单输负号保持草稿");

    // 4. 外部值变化（如切换材料或重置参数）：丢弃本地草稿，显示新外部值
    parentValue = 85;
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "85", "外部从 NaN 切换到新数值时丢弃草稿");

    // 有非空草稿 "85.00" 时若外部切换为不同值 120，同样立即丢弃草稿
    el.props.onChange({ target: { value: "85.00" } });
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "85.00");

    parentValue = 120;
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "120", "外部数值变化为不同数字时丢弃旧草稿");

    // 5. 失焦（onBlur）：清空草稿使 "120.00" 归一化回 "120"，并转发外部 onBlur
    el.props.onChange({ target: { value: "120.00" } });
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "120.00");

    let blurCalled = 0;
    el = driver.render({
      value: parentValue,
      onChangeValue,
      onBlur: () => {
        blurCalled += 1;
      },
    });
    el.props.onBlur({});
    assert.equal(blurCalled, 1);
    el = driver.render({ value: parentValue, onChangeValue });
    assert.equal(el.props.value, "120", "失焦后清空草稿并归一化为外部数值文本");

    // 6. C8：LaserBenchSection 内嵌时 extractDryRun 与 initialDryRun 同步携带并刷新 can_edit_operator_settings
    const extracted = extractDryRun({
      laser_dry_run_enabled: false,
      dry_run_max_feed_mm_min: 1800,
      can_edit_operator_settings: false,
    });
    assert.equal(extracted.can_edit_operator_settings, false);
    const readonlyEmbeddedHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        connectionStatus: { connected: true },
        initialDryRun: extracted,
      }),
    );
    assert.doesNotMatch(
      readonlyEmbeddedHtml,
      /id="voice-laser-dry-run-toggle"/,
      "内嵌 LaserBenchSection 在 initialDryRun.can_edit_operator_settings=false 时隐藏空跑开关",
    );
  } finally {
    await server.close();
  }
});
