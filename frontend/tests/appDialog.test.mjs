import test from "node:test";
import assert from "node:assert/strict";
import {
  enterKeyOutcome,
  getCurrentDialog,
  isHostMounted,
  parseLegacyMessage,
  abandonDialogs,
  clearEstopPending,
  resetDialogs,
  showEstopResult,
  resolveDialog,
  showAlert,
  showChoice,
  showConfirm,
  subscribe,
  trapTabTarget,
} from "../src/appDialog.js";

test("parseLegacyMessage 拆分【标题】与正文", () => {
  const parsed = parseLegacyMessage("【发送失败 · 设备未连接】\n\n未检测到网络控制器连接。");
  assert.equal(parsed.title, "发送失败 · 设备未连接");
  assert.equal(parsed.body, "未检测到网络控制器连接。");

  const plain = parseLegacyMessage("请先生成测试矩阵");
  assert.equal(plain.title, "");
  assert.equal(plain.body, "请先生成测试矩阵");
});

test("未挂载 Host 时降级到原生弹窗且不会静默丢失", async () => {
  resetDialogs();
  assert.equal(isHostMounted(), false);
  const calls = [];
  globalThis.window = {
    alert: (text) => calls.push(["alert", text]),
    confirm: (text) => {
      calls.push(["confirm", text]);
      return true;
    },
  };
  try {
    await showAlert("【发送失败】\n\n原因 X", { tone: "error" });
    const ok = await showConfirm("删除吗？");
    assert.equal(ok, true);
    assert.deepEqual(calls, [
      ["alert", "发送失败\n\n原因 X"],
      ["confirm", "请确认\n\n删除吗？"],
    ]);
  } finally {
    delete globalThis.window;
  }
});

test("挂载 Host 后按队列顺序展示，并按用户操作 resolve", async () => {
  resetDialogs();
  const seen = [];
  const unsubscribe = subscribe((d) => seen.push(d ? d.title : null));
  assert.equal(isHostMounted(), true);

  const alertDone = showAlert("【发送失败 · 设备未连接】\n\n请先握手探测", { tone: "error" });
  const confirmDone = showConfirm("确定要删除材料吗？", { title: "删除材料", danger: true });

  let current = getCurrentDialog();
  assert.equal(current.kind, "alert");
  assert.equal(current.tone, "error");
  assert.equal(current.title, "发送失败 · 设备未连接");
  assert.equal(current.message, "请先握手探测");

  assert.equal(resolveDialog(current.id, true), true);
  await alertDone;

  current = getCurrentDialog();
  assert.equal(current.kind, "confirm");
  assert.equal(current.title, "删除材料");
  assert.equal(current.danger, true);
  resolveDialog(current.id, false);
  assert.equal(await confirmDone, false);

  assert.equal(getCurrentDialog(), null);
  assert.deepEqual(seen, [null, "发送失败 · 设备未连接", "删除材料", null]);

  unsubscribe();
  assert.equal(isHostMounted(), false);
});

test("显式 title 优先于消息中的【】标题；未知 tone 回退 info", async () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  const p = showAlert("【旧标题】\n\n正文", { title: "新标题", tone: "weird" });
  const current = getCurrentDialog();
  assert.equal(current.title, "新标题");
  assert.equal(current.message, "【旧标题】\n\n正文");
  assert.equal(current.tone, "info");
  resolveDialog(current.id, true);
  await p;
  unsubscribe();
});

// 2026-10-15：桌面端 Tauri 的 window.confirm 是返回 Promise 的异步函数，直接当布尔值会永远“确认”。
test("原生降级会等待异步 confirm，并在出错时按取消处理", async () => {
  const saved = globalThis.window;
  try {
    for (const [confirm, expectConfirm, expectChoice] of [
      [async () => false, false, "cancel"],
      [async () => true, true, "confirm"],
      [() => false, false, "cancel"],
      [async () => { throw new Error("not allowed"); }, false, "dismiss"],
      [undefined, false, "dismiss"],
    ]) {
      globalThis.window = { confirm, alert: async () => {} };
      assert.equal(await showConfirm("删除？"), expectConfirm);
      assert.equal(await showChoice("怎么办？"), expectChoice);
    }
    globalThis.window = { alert: async () => { throw new Error("blocked"); } };
    await showAlert("提示");
  } finally {
    globalThis.window = saved;
  }
});

test("原生降级：清单和警告照样看得到，要勾选的确认一律不放行", async () => {
  const saved = globalThis.window;
  const asked = [];
  const told = [];
  globalThis.window = { confirm: async (text) => { asked.push(text); return true; }, alert: async (text) => { told.push(text); } };
  try {
    assert.equal(await showConfirm("激光马上会亮", { title: "开始雕刻？", items: [["材料", "椴木 3 mm"]], warning: "戴好护目镜" }), true);
    assert.match(asked[0], /材料：椴木 3 mm/);
    assert.match(asked[0], /戴好护目镜/);

    assert.equal(await showConfirm("激光马上会亮", { title: "开始雕刻？", requireCheck: "我已经换了料" }), false);
    assert.equal(asked.length, 1, "原生弹窗没有勾选框，不能拿“确定”当作已勾选");
    assert.match(told[0], /我已经换了料/);
  } finally {
    globalThis.window = saved;
  }
});

test("defaultFocus 只认 cancel，默认仍落在确认按钮", () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    void showConfirm("删除？", { danger: true, defaultFocus: "cancel" });
    assert.equal(getCurrentDialog().defaultFocus, "cancel");
    resetDialogs();
    void showConfirm("删除？", { danger: true });
    assert.equal(getCurrentDialog().defaultFocus, "confirm");
    resetDialogs();
    void showConfirm("删除？", { defaultFocus: "bogus" });
    assert.equal(getCurrentDialog().defaultFocus, "confirm");
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("危险确认框（默认焦点在取消）里焦点不在按钮上时回车不会确认", () => {
  const danger = { kind: "confirm", defaultFocus: "cancel", danger: true };
  // 点了说明文字（焦点落到 body）或弹出后 30 ms 内焦点还没挪过来：回车只把焦点拉回取消键
  assert.equal(enterKeyOutcome(danger, undefined), "focus-cancel");
  assert.equal(enterKeyOutcome(danger, null), "focus-cancel");
  assert.equal(enterKeyOutcome(danger, ""), "focus-cancel");
  assert.equal(enterKeyOutcome({ ...danger, kind: "choice" }, undefined), "focus-cancel");
  // 焦点就在某个按钮上：按那个按钮办；明确把焦点移到确认键再回车才确认
  assert.equal(enterKeyOutcome(danger, "cancel"), "cancel");
  assert.equal(enterKeyOutcome(danger, "dismiss"), "dismiss");
  assert.equal(enterKeyOutcome(danger, "confirm"), "confirm");
});

test("普通确认框与输入框弹窗回车仍然确认", () => {
  assert.equal(enterKeyOutcome({ kind: "confirm", defaultFocus: "confirm" }, undefined), "confirm");
  assert.equal(enterKeyOutcome({ kind: "alert", defaultFocus: "confirm" }, undefined), "confirm");
  assert.equal(enterKeyOutcome({ kind: "prompt", defaultFocus: "confirm" }, undefined), "confirm");
  // 输入框弹窗在输入框里回车就是提交，即使有人给它传了 defaultFocus: "cancel"
  assert.equal(enterKeyOutcome({ kind: "prompt", defaultFocus: "cancel" }, undefined), "confirm");
  assert.equal(enterKeyOutcome(null, undefined), "confirm");
});

test("showConfirm 的危险选项带到弹窗状态里，回车判定用得上", () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    void showConfirm("清空？", { danger: true, defaultFocus: "cancel" });
    assert.equal(enterKeyOutcome(getCurrentDialog(), undefined), "focus-cancel");
    resetDialogs();
    // H6：只传 danger: true（不改默认焦点，defaultFocus 仍为 "confirm"）时，焦点不在确认键上按回车同样不确认并拉回取消
    void showConfirm("删除？", { danger: true });
    assert.equal(getCurrentDialog().defaultFocus, "confirm");
    assert.equal(enterKeyOutcome(getCurrentDialog(), undefined), "focus-cancel");
    assert.equal(enterKeyOutcome(getCurrentDialog(), null), "focus-cancel");
    assert.equal(enterKeyOutcome(getCurrentDialog(), ""), "focus-cancel");
    assert.equal(enterKeyOutcome(getCurrentDialog(), "confirm"), "confirm");
    assert.equal(enterKeyOutcome(getCurrentDialog(), "cancel"), "cancel");
    assert.equal(enterKeyOutcome(getCurrentDialog(), "dismiss"), "dismiss");
    resetDialogs();
    void showChoice("缩短保留时长？", { danger: true });
    assert.equal(getCurrentDialog().defaultFocus, "confirm");
    assert.equal(enterKeyOutcome(getCurrentDialog(), undefined), "focus-cancel");
    assert.equal(enterKeyOutcome(getCurrentDialog(), "confirm"), "confirm");
    resetDialogs();
    // prompt / alert 即使带了 danger 也不拦截输入框回车或单按钮关闭
    assert.equal(enterKeyOutcome({ kind: "prompt", danger: true, defaultFocus: "confirm" }, undefined), "confirm");
    assert.equal(enterKeyOutcome({ kind: "alert", danger: true, defaultFocus: "confirm" }, undefined), "confirm");
    void showConfirm("继续？");
    assert.equal(enterKeyOutcome(getCurrentDialog(), undefined), "confirm");
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("Tab 在弹窗内循环：焦点在弹窗外时拉回，首尾互相接上，中间交给浏览器", () => {
  assert.equal(trapTabTarget(0, -1, false), null, "没有可聚焦元素不接管");
  assert.equal(trapTabTarget(3, -1, false), 0, "焦点在弹窗外：Tab 进第一个");
  assert.equal(trapTabTarget(3, -1, true), 2, "焦点在弹窗外：Shift+Tab 进最后一个");
  assert.equal(trapTabTarget(3, 2, false), 0, "最后一个再 Tab 回到第一个");
  assert.equal(trapTabTarget(3, 0, true), 2, "第一个再 Shift+Tab 回到最后一个");
  assert.equal(trapTabTarget(3, 1, false), null);
  assert.equal(trapTabTarget(3, 1, true), null);
});

test("AppDialogHost 的回车处理走 enterKeyOutcome，弹窗容器可接收焦点并按 Tab 循环", async () => {
  const { readFileSync } = await import("node:fs");
  const source = readFileSync(new URL("../src/components/AppDialog.jsx", import.meta.url), "utf8");
  assert.match(source, /enterKeyOutcome\(dialog, action\)/);
  assert.match(source, /outcome === "focus-cancel"[\s\S]{0,80}cancelRef\.current\?\.focus\(\)/);
  assert.match(source, /tabIndex=\{-1\}/, "点说明文字时焦点留在弹窗容器内，不掉到 body");
  assert.match(source, /trapTabTarget\(/);
});

test("按下急停只作废等待确认的弹窗，急停结果只被新一轮结果顶替，没停住的排最前", async () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    const pending = showConfirm("开始雕刻？");
    void showAlert("普通提示");
    void showEstopResult("A 已发送", { run: 1, tone: "warning", target: "tcp:a:23" });
    void showEstopResult("B 没停住", { run: 1, tone: "error", target: "tcp:b:23" });
    assert.equal(getCurrentDialog().message, "B 没停住", "急停结果排在普通弹窗前，没停住的最先看到");
    abandonDialogs();
    assert.equal(await pending, false, "等待确认的发送作废");
    assert.equal(getCurrentDialog().message, "B 没停住");

    void showEstopResult("还没返回", { run: 1, pending: true, tone: "error" });
    assert.equal(getCurrentDialog().message, "B 没停住", "等待提示不顶替真正的结果");
    void showEstopResult("C 已发送", { run: 2, tone: "warning", target: ["tcp:a:23", "tcp:b:23"] });
    assert.equal(getCurrentDialog().message, "C 已发送", "新一轮结果顶替旧结果和等待提示");
    resolveDialog(getCurrentDialog().id, true);
    assert.equal(getCurrentDialog(), null);
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("不知道是哪台的急停结果互不顶替；一条失败涉及两台时，只停住其中一台不能顶掉", () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  const drain = () => {
    const seen = [];
    for (let head = getCurrentDialog(); head; head = getCurrentDialog()) {
      seen.push(head.message);
      resolveDialog(head.id, true);
    }
    return seen;
  };
  try {
    for (const target of ["", [""], ["tcp:a:23", ""], undefined]) {
      void showEstopResult("失败", { run: 1, tone: "error", target });
      void showEstopResult("成功", { run: 2, tone: "warning" });
      assert.deepEqual(drain(), ["失败", "成功"], `说不清是哪台：${JSON.stringify(target)}`);
    }
    void showEstopResult("说不清 1", { run: 1, tone: "warning" });
    void showEstopResult("说不清 2", { run: 2, tone: "warning" });
    assert.deepEqual(drain(), ["说不清 1", "说不清 2"]);

    void showEstopResult("A、B 没停住", { run: 1, tone: "error", target: ["tcp:a:23", "tcp:b:23"] });
    void showEstopResult("A 已发送", { run: 2, tone: "warning", target: "tcp:a:23" });
    assert.deepEqual(drain(), ["A、B 没停住", "A 已发送"]);
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("先给的急停提示由同一轮补发结果顶替；等待提示在请求都返回后清掉，已有结果时不插入", () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    void showEstopResult("请用实体急停", { run: 1, interim: true, tone: "warning" });
    void showEstopResult("还没返回", { run: 1, pending: true, tone: "error" });
    void showEstopResult("补发没成功：超时", { run: 1, tone: "error" });
    assert.equal(getCurrentDialog().message, "补发没成功：超时");
    resolveDialog(getCurrentDialog().id, true);
    assert.equal(getCurrentDialog(), null, "先给的提示已被顶替，等待提示没有插入");

    void showEstopResult("还没返回", { run: 2, pending: true, tone: "error" });
    assert.equal(getCurrentDialog().message, "还没返回");
    clearEstopPending();
    assert.equal(getCurrentDialog(), null);
  } finally {
    resetDialogs();
    unsubscribe();
  }
});

test("换机急停：A 失败后 B、C 成功不能顶掉 A 的失败提示，仅同一台设备 A 的新结果才能顶掉", () => {
  resetDialogs();
  const unsubscribe = subscribe(() => {});
  try {
    void showEstopResult("当前已连接设备（192.0.2.1:23）：连接断开", {
      run: 1,
      tone: "error",
      target: "tcp:192.0.2.1:23",
    });
    void showEstopResult("192.0.2.2:23：急停 0x18 已写出", {
      run: 2,
      tone: "warning",
      target: "tcp:192.0.2.2:23",
    });
    void showEstopResult("192.0.2.3:23：急停 0x18 已写出", {
      run: 3,
      tone: "warning",
      target: "tcp:192.0.2.3:23",
    });
    assert.match(
      getCurrentDialog()?.message || "",
      /192\.0\.2\.1:23/,
      "B、C 成功后 A 的失败提示必须仍在队头",
    );
    assert.equal(getCurrentDialog()?.tone, "error");

    // 仅同一台设备 A 的更新结果可以顶掉 A 的失败提示
    void showEstopResult("192.0.2.1:23：急停 0x18 已写出", {
      run: 4,
      tone: "warning",
      target: "tcp:192.0.2.1:23",
    });
    assert.equal(getCurrentDialog()?.tone, "warning");
    assert.match(getCurrentDialog()?.message || "", /192\.0\.2\.1:23/);
  } finally {
    resetDialogs();
    unsubscribe();
  }
});
