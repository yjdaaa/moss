import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  MODAL_LAYER_ATTR,
  MODAL_LAYER_SELECTOR,
  getTopmostModalContainer,
  isEscapeKeyEvent,
  isTopmostModalBackdrop,
} from "../src/ui/modalStack.js";
import { getViteSsrServer } from "./_viteSsr.mjs";

const SRC_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");

test("modalStack 统一识别旧弹窗与新 data-modal-layer，并正确比较层级栈", () => {
  assert.match(MODAL_LAYER_SELECTOR, new RegExp(`\\[${MODAL_LAYER_ATTR}\\]`));

  const oldSettings = { id: "settings", z: "115", closest: () => null };
  const newSheet = { id: "sheet", z: "115", closest: () => null };
  const newSheet2 = { id: "sheet2", z: "116", closest: () => null };
  const newPicker = { id: "picker", z: "9999", closest: () => null };
  const hiddenSheet = { id: "hidden", z: "9999", display: "none", closest: () => null };
  const inObMain = { id: "in-ob-main", z: "200", closest: (s) => (s === ".ob-main" ? {} : null) };
  const appDialogEl = { id: "app-dialog" };
  const appDialogScrim = { id: "app-dialog-scrim", z: "150", contains: (child) => child === appDialogEl, closest: () => null };

  const mockWin = {
    getComputedStyle: (el) => ({
      zIndex: el.z || "0",
      display: el.display || "grid",
      visibility: el.visibility || "visible",
      opacity: el.opacity ?? "1",
    }),
  };
  const makeDoc = (list, dialog = null) => ({
    querySelector: (sel) => (sel === '[data-testid="app-dialog"]' ? dialog : null),
    querySelectorAll: (sel) => (sel === MODAL_LAYER_SELECTOR ? list : []),
  });

  // 同层级后挂载优先（新 Sheet 在旧设置之后）
  assert.equal(getTopmostModalContainer(makeDoc([oldSettings, newSheet]), mockWin), newSheet);
  assert.equal(isTopmostModalBackdrop(newSheet, makeDoc([oldSettings, newSheet]), mockWin), true);
  assert.equal(isTopmostModalBackdrop(oldSettings, makeDoc([oldSettings, newSheet]), mockWin), false);

  // 叠第二层 Sheet 与 Picker 压在 Sheet 之上
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, newSheet2]), mockWin), newSheet2);
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, newPicker, hiddenSheet]), mockWin), newPicker);
  assert.equal(isTopmostModalBackdrop(newSheet, makeDoc([newSheet, newPicker]), mockWin), false);
  assert.equal(isTopmostModalBackdrop(newPicker, makeDoc([newSheet, newPicker]), mockWin), true);

  // 新弹层刚打开、淡入还在全透明时也算最顶层；旧弹窗全透明仍视为没显示
  const fadingSheet = { id: "fading", z: "115", opacity: "0", hasAttribute: (name) => name === MODAL_LAYER_ATTR, closest: () => null };
  const transparentOld = { id: "transparent-old", z: "115", opacity: "0", hasAttribute: () => false, closest: () => null };
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, fadingSheet]), mockWin), fadingSheet);
  assert.equal(isTopmostModalBackdrop(newSheet, makeDoc([newSheet, fadingSheet]), mockWin), false);
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, transparentOld]), mockWin), newSheet);

  // .ob-main 内部弹窗降级为 1，低于 Portal 弹层
  assert.equal(getTopmostModalContainer(makeDoc([inObMain, newSheet]), mockWin), newSheet);

  // app-dialog 始终最优先；排除其外层遮罩时不会反过来返回自身内部 app-dialog
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, appDialogScrim], appDialogEl), mockWin), appDialogEl);
  assert.equal(isTopmostModalBackdrop(appDialogScrim, makeDoc([newSheet, appDialogScrim], appDialogEl), mockWin), true);
  assert.equal(isTopmostModalBackdrop(newSheet, makeDoc([newSheet, appDialogScrim], appDialogEl), mockWin), false);
  assert.equal(getTopmostModalContainer(makeDoc([newSheet, appDialogScrim], appDialogEl), mockWin, appDialogScrim), newSheet);
});

test("三处最顶层判断源码均已接入 data-modal-layer", () => {
  const inlineSrc = readFileSync(path.join(SRC_DIR, "shared/ai/components/slotConfigHelpers.js"), "utf8");
  const drawSrc = readFileSync(path.join(SRC_DIR, "features/draw/DrawWorkspace.jsx"), "utf8");
  const backSrc = readFileSync(path.join(SRC_DIR, "app/backNavigation.js"), "utf8");
  const menuEscSrc = readFileSync(path.join(SRC_DIR, "ui/useMenuEscape.js"), "utf8");
  assert.match(inlineSrc, /\[data-modal-layer\]/);
  assert.match(drawSrc, /<Sheet key=\{panel\}/);
  assert.doesNotMatch(backSrc, /draw-drawer/);
  assert.match(backSrc, /ui\/modalStack\.js/);
  assert.match(menuEscSrc, /\.\/modalStack\.js/);
});

test("Sheet 纯逻辑与 SSR：Esc / 输入法组合键 / 遮罩拖选 / 忙时不可关 / 按急停收起", async () => {
  const server = await getViteSsrServer();
  const {
    Sheet,
    canSheetCloseOnEscape,
    resolveSheetLayerZIndex,
    shouldCloseOnBackdropClick,
  } = await server.ssrLoadModule("/src/ui/Sheet.jsx");

  // Esc 规则
  assert.equal(isEscapeKeyEvent({ key: "Escape" }), true);
  assert.equal(isEscapeKeyEvent({ key: "Escape", isComposing: true }), false, "中文输入法组合态忽略 Esc");
  assert.equal(isEscapeKeyEvent({ key: "Escape", keyCode: 229 }), false, "keyCode 229 忽略 Esc");
  assert.equal(isEscapeKeyEvent({ key: "Escape", defaultPrevented: true }), false);

  assert.equal(canSheetCloseOnEscape({ key: "Escape" }, { canClose: true, isTopmost: true }), true);
  assert.equal(canSheetCloseOnEscape({ key: "Escape" }, { canClose: false, isTopmost: true }), false, "忙时不可关");
  assert.equal(canSheetCloseOnEscape({ key: "Escape" }, { canClose: true, isTopmost: false }), false, "非顶层不关");

  // 遮罩拖选防误关
  assert.equal(shouldCloseOnBackdropClick({ startedOnBackdrop: true, endedOnBackdrop: true, canClose: true }), true);
  assert.equal(shouldCloseOnBackdropClick({ startedOnBackdrop: true, endedOnBackdrop: false, canClose: true }), false, "遮罩拖入面板内不误关");
  assert.equal(shouldCloseOnBackdropClick({ startedOnBackdrop: false, endedOnBackdrop: true, canClose: true }), false, "面板内拖出到遮罩不误关");
  assert.equal(shouldCloseOnBackdropClick({ startedOnBackdrop: true, endedOnBackdrop: true, canClose: false }), false, "忙时点遮罩不可关");

  // 层级映射
  assert.equal(resolveSheetLayerZIndex("sheet"), "var(--m-z-sheet)");
  assert.equal(resolveSheetLayerZIndex("approval"), "var(--m-z-approval)");
  assert.equal(resolveSheetLayerZIndex("unknown"), "var(--m-z-sheet)");

  // SSR：关闭时不渲染；打开时带 .m-ui、data-modal-layer、忙时禁用关闭钮；默认单关闭入口（仅右上角 ×）
  assert.equal(renderToStaticMarkup(React.createElement(Sheet, { open: false, title: "写几个字" })), "");
  const busyHtml = renderToStaticMarkup(
    React.createElement(Sheet, { open: true, title: "写几个字", size: "md", canClose: false }, "正文"),
  );
  assert.match(busyHtml, /class="m-ui m-scrim"/);
  assert.match(busyHtml, /data-modal-layer="sheet"/);
  assert.match(busyHtml, /role="dialog" aria-modal="true"/);
  assert.match(busyHtml, /m-sheet-md m-raised/);
  assert.match(busyHtml, /aria-label="关闭"[^>]*disabled=""|disabled=""[^>]*aria-label="关闭"/);
  assert.doesNotMatch(busyHtml, />取消</, "默认 Sheet 不再渲染左侧重复的「取消」");

  // 传有含义 closeLabel 时显示文字关闭钮并去掉右上角 ×；headerLeft={null} 与新默认完全兼容
  const doneHtml = renderToStaticMarkup(
    React.createElement(Sheet, { open: true, title: "更多设置", closeLabel: "完成" }, "正文"),
  );
  assert.match(doneHtml, />完成</);
  assert.doesNotMatch(doneHtml, /aria-label="关闭"/, "有含义文字关闭时不得再出现右上角 ×");

  const compatNullLeft = renderToStaticMarkup(
    React.createElement(Sheet, { open: true, title: "兼容检查", headerLeft: null }, "正文"),
  );
  assert.match(compatNullLeft, /aria-label="关闭"/);
  assert.equal((compatNullLeft.match(/class="m-sb-(?:left|right)"><button/g) || []).length, 1, "顶部只留一个关闭入口");

  // 源码守卫：abandonOnEstop 订阅 estopBus；默认聚焦面板容器（无初始按钮蓝圈）且从容器按 Tab/Shift+Tab 进内部控件
  const sheetSrc = readFileSync(path.join(SRC_DIR, "ui/Sheet.jsx"), "utf8");
  assert.match(sheetSrc, /onEstopPressed\(/);
  assert.match(sheetSrc, /if \(!open \|\| !abandonOnEstop\) return undefined;/);
  assert.match(sheetSrc, /initialFocusRef:\s*initialFocusRef \|\| dialogRef/);

  const { resolveModalTabWrap } = await server.ssrLoadModule("/src/ui/useModalFocusTrap.js");
  const btnFirst = { id: "first" };
  const btnLast = { id: "last" };
  const fakeSheetDialog = {
    contains: (el) => el === fakeSheetDialog || el === btnFirst || el === btnLast,
    querySelectorAll: () => [btnFirst, btnLast],
  };
  assert.equal(resolveModalTabWrap({ dialogEl: fakeSheetDialog, activeElement: fakeSheetDialog, shiftKey: false }), btnFirst);
  assert.equal(resolveModalTabWrap({ dialogEl: fakeSheetDialog, activeElement: fakeSheetDialog, shiftKey: true }), btnLast);
});

test("Picker 定位纯函数、分组/禁用/读屏与 PickerSelect 触发器", async () => {
  const server = await getViteSsrServer();
  const { Picker, PickerSelect, computePickerPosition, normalizePickerGroups } = await server.ssrLoadModule("/src/ui/Picker.jsx");

  // 空间充足：向下右对齐展开
  const below = computePickerPosition({
    anchorRect: { left: 600, right: 900, top: 200, bottom: 244 },
    popSize: { width: 308, height: 220 },
    viewport: { width: 1440, height: 900 },
    safeTop: 64,
  });
  assert.equal(below.flipped, false);
  assert.equal(below.top, 250);
  assert.equal(below.left, 592);

  // matchAnchorWidth 左对齐且至少与触发按钮同宽
  const matched = computePickerPosition({
    anchorRect: { left: 120, right: 500, top: 200, bottom: 240, width: 380 },
    popSize: { width: 308, height: 220 },
    viewport: { width: 1440, height: 900 },
    safeTop: 64,
    matchAnchorWidth: true,
  });
  assert.equal(matched.left, 120);
  assert.equal(matched.minWidth, 380);

  // 靠近底部：自动上翻
  const above = computePickerPosition({
    anchorRect: { left: 600, right: 900, top: 760, bottom: 804 },
    popSize: { width: 308, height: 220 },
    viewport: { width: 1440, height: 900 },
    safeTop: 64,
  });
  assert.equal(above.flipped, true);
  assert.equal(above.top, 534);

  // 窗口很矮：顶部仍不越过急停安全线 safeTop
  const clamped = computePickerPosition({
    anchorRect: { left: 20, right: 120, top: 100, bottom: 140 },
    popSize: { width: 308, height: 400 },
    viewport: { width: 1440, height: 420 },
    safeTop: 72,
  });
  assert.ok(clamped.top >= 72, `top=${clamped.top} 不得盖过急停安全线 72`);
  assert.ok(clamped.left >= 12, `left=${clamped.left} 不得伸出左边缘`);

  // 分组归一化：支持平铺与分组两种写法
  assert.equal(normalizePickerGroups([{ value: "a", label: "A" }]).length, 1);
  const grouped = normalizePickerGroups([], [
    { label: "木头", options: [{ value: "wood", label: "椴木" }] },
    { label: "金属", options: [{ value: "alu", label: "氧化铝", disabled: true }] },
  ]);
  assert.equal(grouped.length, 2);

  const popHtml = renderToStaticMarkup(
    React.createElement(Picker, {
      open: true,
      title: "选择材料",
      value: "wood",
      groups: [
        { label: "常用木板", options: [{ value: "wood", label: "椴木", subtitle: "3 mm" }] },
        { label: "其他材质", options: [{ value: "acrylic", label: "亚克力", disabled: true }] },
      ],
    }),
  );
  assert.match(popHtml, /data-modal-layer="picker"/);
  assert.match(popHtml, /data-open-menu="true"/);
  assert.match(popHtml, /role="group" aria-labelledby=/);
  assert.match(popHtml, /class="m-pop-group-label"[^>]*>常用木板</);
  assert.match(popHtml, /role="option"[^>]*aria-selected="true"/);
  assert.match(popHtml, /role="option"[^>]*aria-disabled="true"[^>]*disabled=""|disabled=""[^>]*role="option"[^>]*aria-disabled="true"/);

  const selectHtml = renderToStaticMarkup(
    React.createElement(PickerSelect, {
      id: "test-baud",
      title: "通信速率",
      value: "115200",
      options: [{ value: "115200", label: "115200（默认）" }],
    }),
  );
  assert.match(selectHtml, /id="test-baud"/);
  assert.match(selectHtml, /data-value="115200"/);
  assert.match(selectHtml, /aria-haspopup="listbox"/);
  assert.match(selectHtml, /aria-expanded="false"/);
  assert.match(selectHtml, /115200（默认）/);
});

test("appDialog 新能力：清单、警告条、勾选后才能确认，未勾选时回车不得绕过确认", async () => {
  const server = await getViteSsrServer();
  const {
    enterKeyOutcome,
    getCurrentDialog,
    resetDialogs,
    showConfirm,
    subscribe,
  } = await server.ssrLoadModule("/src/ui/appDialog.js");
  const { AppDialogHost } = await server.ssrLoadModule("/src/ui/AppDialog.jsx");

  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    void showConfirm("激光马上会亮，请先看一眼。", {
      title: "开始雕刻？",
      items: [["材料", "椴木 3 mm"], { label: "大小", value: "40 × 15 mm", mono: true }],
      warning: "请确认已戴好护目镜，材料放稳。",
      requireCheck: "这份刚刻过。我已经换了料，或挪了位置",
      confirmText: "确认开刻",
    });

    const cur = getCurrentDialog();
    assert.deepEqual(cur.items, [
      { label: "材料", value: "椴木 3 mm", mono: false },
      { label: "大小", value: "40 × 15 mm", mono: true },
    ]);
    assert.deepEqual(cur.warning, { text: "请确认已戴好护目镜，材料放稳。", tone: "warn", title: "" });
    assert.deepEqual(cur.requireCheck, { label: "这份刚刻过。我已经换了料，或挪了位置", description: "" });

    // 未勾选时：无论焦点在空白处还是确认按钮，回车都拦下
    assert.equal(enterKeyOutcome(cur, undefined, { checked: false }), "focus-check");
    assert.equal(enterKeyOutcome(cur, "confirm", { checked: false }), "focus-check");
    assert.equal(enterKeyOutcome(cur, "cancel", { checked: false }), "cancel");
    // 勾选后放行
    assert.equal(enterKeyOutcome(cur, "confirm", { checked: true }), "confirm");

    // AppDialogHost SSR 使用新样式并渲染清单/警告/勾选锁
    const html = renderToStaticMarkup(React.createElement(AppDialogHost));
    assert.match(html, /class="m-ui m-scrim m-scrim-over"/);
    assert.match(html, /data-modal-layer="dialog"/);
    assert.match(html, /data-testid="app-dialog"/);
    assert.match(html, /data-testid="app-dialog-items"/);
    assert.match(html, /椴木 3 mm/);
    assert.match(html, /data-testid="app-dialog-warning"/);
    assert.match(html, /请确认已戴好护目镜/);
    assert.match(html, /data-testid="app-dialog-check"/);
    assert.match(html, /我已经换了料/);
    assert.match(html, /data-dialog-action="confirm"[^>]*disabled=""|disabled=""[^>]*data-dialog-action="confirm"/, "未勾选前确认按钮须禁用");
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("ToastStack 常驻 live 区域，支持操作按钮、可关闭与错误 alert 语义", async () => {
  const server = await getViteSsrServer();
  const { ToastStack } = await server.ssrLoadModule("/src/ui/Toast.jsx");

  const emptyHtml = renderToStaticMarkup(React.createElement(ToastStack, { items: [] }));
  assert.match(emptyHtml, /aria-live="polite"/);

  const html = renderToStaticMarkup(
    React.createElement(ToastStack, {
      items: [
        { key: "1", tone: "ok", title: "刻好了", detail: "等冷却一会儿再取", actionLabel: "去看看", durationMs: 8000 },
        { key: "2", tone: "bad", title: "连接已断开", dismissible: false },
      ],
      onAction: () => {},
      onDismiss: () => {},
    }),
  );
  assert.match(html, /role="status"/);
  assert.match(html, /去看看/);
  assert.match(html, /animation-duration:8000ms/);
  assert.match(html, /role="alert"/);
  assert.match(html, /连接已断开/);
});
