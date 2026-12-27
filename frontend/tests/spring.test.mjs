import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SPRING_PRESETS, createSpring, prefersReducedMotion, stepSpring } from "../src/ui/spring.js";
import { measureIndicatorBox } from "../src/ui/useSlidingIndicator.js";
import {
  containsSensitiveOverlayContent,
  resolveGhostZIndex,
  sanitizeGhostTree,
} from "../src/ui/overlayGhost.js";
import { computeCapsuleDockLayout, computeCapsuleMorphFrame } from "../src/ui/capsuleMorph.js";
import { getViteSsrServer } from "./_viteSsr.mjs";

function createFakeClock() {
  let now = 0;
  let nextId = 1;
  const queue = new Map();
  return {
    now: () => now,
    raf: (fn) => {
      const id = nextId++;
      queue.set(id, fn);
      return id;
    },
    caf: (id) => {
      queue.delete(id);
    },
    pendingCount: () => queue.size,
    stepFrame: (dtMs = 16) => {
      now += dtMs;
      const entries = [...queue.entries()];
      queue.clear();
      for (const [, fn] of entries) fn(now);
    },
  };
}

test("SPRING_PRESETS 集中声明演示拍板参数", () => {
  assert.deepEqual(SPRING_PRESETS.open, { omega: 17, zeta: 0.76 });
  assert.deepEqual(SPRING_PRESETS.close, { omega: 24, zeta: 1 });
  assert.deepEqual(SPRING_PRESETS.capsuleOpen, { omega: 15, zeta: 0.78 });
  assert.deepEqual(SPRING_PRESETS.capsuleClose, { omega: 19, zeta: 1 });
  assert.deepEqual(SPRING_PRESETS.indicator, { omega: 22, zeta: 0.82 });
});

test("弹簧能够收敛到位：打开略带弹性，收起临界阻尼不回弹", () => {
  // 打开：ω=17, ζ=0.76，应出现轻微过冲（> 1）并精确收敛到 1
  const openClock = createFakeClock();
  const openFrames = [];
  let openSettled = null;
  const openSpring = createSpring({
    initial: 0,
    onUpdate: (v) => openFrames.push(v),
    onSettled: (v) => { openSettled = v; },
    raf: openClock.raf,
    caf: openClock.caf,
    now: openClock.now,
    isReducedMotion: () => false,
  });

  openSpring.go(1, SPRING_PRESETS.open);
  for (let i = 0; i < 80 && openSpring.isRunning(); i += 1) {
    openClock.stepFrame(16);
  }
  assert.equal(openSpring.isRunning(), false, "打开弹簧应在有限帧内停止");
  assert.equal(openSpring.getValue(), 1, "最终位置应精确等于目标 1");
  assert.equal(openSpring.getVelocity(), 0, "到位后速度归零");
  assert.equal(openSettled, 1, "应触发 onSettled");
  assert.ok(Math.max(...openFrames) > 1.01, `欠阻尼应有轻微回弹，实测峰值=${Math.max(...openFrames)}`);

  // 收起：ω=24, ζ=1，从 1 收到 0，单调不回弹且约 0.2~0.35s 到位
  const closeClock = createFakeClock();
  const closeFrames = [];
  const closeSpring = createSpring({
    initial: 1,
    onUpdate: (v) => closeFrames.push(v),
    raf: closeClock.raf,
    caf: closeClock.caf,
    now: closeClock.now,
    isReducedMotion: () => false,
  });
  closeSpring.go(0, SPRING_PRESETS.close);
  for (let i = 0; i < 60 && closeSpring.isRunning(); i += 1) {
    closeClock.stepFrame(16);
  }
  assert.equal(closeSpring.getValue(), 0, "收起应精确落到 0");
  assert.ok(closeFrames.every((v) => v >= 0 && v <= 1), "临界阻尼收起不应越过 0 回弹");
  for (let i = 1; i < closeFrames.length; i += 1) {
    assert.ok(closeFrames[i] <= closeFrames[i - 1] + 1e-9, "临界阻尼收起应单调下降");
  }
});

test("弹簧中途改向不跳变，并延续当前位置与速度", () => {
  const clock = createFakeClock();
  const trace = [];
  const spring = createSpring({
    initial: 0,
    eps: 0.05,
    onUpdate: (v, vel) => trace.push({ v, vel }),
    raf: clock.raf,
    caf: clock.caf,
    now: clock.now,
    isReducedMotion: () => false,
  });

  spring.go(200, SPRING_PRESETS.indicator);
  clock.stepFrame(16);
  clock.stepFrame(16);
  clock.stepFrame(16);
  const midPos = spring.getValue();
  const midVel = spring.getVelocity();
  assert.ok(midPos > 20 && midPos < 180, `中途位置应在区间内 (${midPos})`);
  assert.ok(midVel > 0, `向右运动期间速度应为正 (${midVel})`);

  // 中途突然折返回 0
  spring.go(0, SPRING_PRESETS.indicator);
  assert.equal(spring.getValue(), midPos, "改目标瞬间不得跳变位置");
  assert.equal(spring.getVelocity(), midVel, "改目标瞬间不得清零速度");

  // 紧接着推进很小一步（2ms）：因为保留正向动量，惯性会先平滑减速再折返，绝不瞬移
  clock.stepFrame(2);
  const afterTinyStep = spring.getValue();
  assert.ok(Math.abs(afterTinyStep - midPos) < 10, "改向后首帧位移必须连续，不跳变");
  assert.ok(spring.getVelocity() < midVel, "改向后加速度朝向新目标，速度开始减小");

  // 继续推进直至收敛到新目标 0
  for (let i = 0; i < 120 && spring.isRunning(); i += 1) {
    clock.stepFrame(16);
  }
  assert.equal(spring.isRunning(), false);
  assert.equal(spring.getValue(), 0, "最终应精确落位到折返后的新目标 0");
});

test("减少动态效果时直接到位，不启动帧循环", () => {
  const clock = createFakeClock();
  const updates = [];
  let settled = null;
  const spring = createSpring({
    initial: 0,
    onUpdate: (v) => updates.push(v),
    onSettled: (v) => { settled = v; },
    raf: clock.raf,
    caf: clock.caf,
    now: clock.now,
    isReducedMotion: () => true,
  });

  spring.go(120, SPRING_PRESETS.indicator);
  assert.equal(clock.pendingCount(), 0, "减少动态效果不得申请 requestAnimationFrame");
  assert.equal(spring.isRunning(), false);
  assert.equal(spring.getValue(), 120);
  assert.deepEqual(updates, [120]);
  assert.equal(settled, 120);

  // prefersReducedMotion 辅助函数安全应对各种 matchMedia 返回值
  assert.equal(prefersReducedMotion({ matchMedia: () => ({ matches: true }) }), true);
  assert.equal(prefersReducedMotion({ matchMedia: () => ({ matches: false }) }), false);
  assert.equal(prefersReducedMotion(null), false);
});

test("stepSpring 对异常输入和过大 dt 具备安全边界", () => {
  const res = stepSpring(0, 0, 10, 5, { omega: 20, zeta: 1 });
  assert.ok(res.value > 0 && res.value < 10, "单帧 dt 钳位到 0.05s，切后台回来不会单帧炸飞");
  assert.deepEqual(stepSpring(NaN, 0, 5, 0.016), { value: 5, velocity: 0, settled: true });
});

test("measureIndicatorBox 精确抵消祖先缩放并累加滚动偏移", () => {
  const container = {
    offsetWidth: 200,
    offsetHeight: 40,
    clientLeft: 1,
    clientTop: 1,
    scrollLeft: 30,
    scrollTop: 0,
    // 模拟外层弹层缩放 0.94x 时的 visual rect
    getBoundingClientRect: () => ({ left: 100, top: 50, width: 188, height: 37.6 }),
  };
  const activeEl = {
    // 本地坐标应为 left=50, top=2, width=80, height=36（未计 clientLeft/scrollLeft 时视觉偏移 50*0.94=47）
    getBoundingClientRect: () => ({ left: 147, top: 51.88, width: 75.2, height: 33.84 }),
  };
  const box = measureIndicatorBox(container, activeEl);
  assert.ok(Math.abs(box.x - 79) < 0.01, `x=${box.x}`);
  assert.ok(Math.abs(box.y - 1) < 0.01, `y=${box.y}`);
  assert.ok(Math.abs(box.w - 80) < 0.01, `w=${box.w}`);
  assert.ok(Math.abs(box.h - 36) < 0.01, `h=${box.h}`);

  assert.equal(measureIndicatorBox(container, { getBoundingClientRect: () => ({ width: 0, height: 0 }) }), null);
  assert.equal(measureIndicatorBox(container, null), null);
});

test("overlayGhost 层级封顶、敏感内容拦截与 DOM 清洗", () => {
  // 层级不高于原弹层，永远低于顶栏急停 200
  assert.equal(resolveGhostZIndex("115"), 115);
  assert.equal(resolveGhostZIndex("150"), 150);
  assert.equal(resolveGhostZIndex("9999"), 199);
  assert.equal(resolveGhostZIndex("auto"), 115);

  // 敏感内容识别（含显示密码后的 data-secret-input、RevealableKey、密钥总管）
  assert.equal(containsSensitiveOverlayContent({
    matches: () => false,
    querySelector: (sel) => (sel.includes("data-secret-input") ? {} : null),
  }), true);
  assert.equal(containsSensitiveOverlayContent({
    matches: () => false,
    querySelector: () => null,
  }), false);

  // DOM 清洗：去 id / data-* / name / role / tabindex / 旧弹层类名，清空密码值，移出 script
  const makeEl = (tag, attrs = {}, classes = [], children = []) => {
    const attrMap = new Map(Object.entries(attrs));
    const classSet = new Set(classes);
    const el = {
      nodeType: 1,
      tagName: tag.toUpperCase(),
      value: attrs.value ?? "",
      removed: false,
      children,
      get attributes() {
        return [...attrMap.entries()].map(([name, value]) => ({ name, value }));
      },
      getAttribute: (k) => (attrMap.has(k) ? attrMap.get(k) : null),
      removeAttribute: (k) => { attrMap.delete(k); },
      classList: {
        remove: (...names) => names.forEach((n) => classSet.delete(n)),
        has: (n) => classSet.has(n),
      },
      remove: () => { el.removed = true; },
      _attrs: attrMap,
      _classes: classSet,
    };
    return el;
  };

  const pwdInput = makeEl("input", { id: "pwd", name: "api_key", type: "password", "data-testid": "k", value: "sk-secret", tabindex: "0" });
  const scriptEl = makeEl("script", {});
  const root = makeEl(
    "div",
    { id: "approval-card", "data-modal-layer": "sheet", "data-estop": "true", role: "dialog", "aria-modal": "true", tabindex: "-1" },
    ["m-sheet", "m-scrim", "send-overlay", "show", "mat-modal-backdrop"],
    [pwdInput, scriptEl],
  );

  sanitizeGhostTree(root);
  assert.equal(root._attrs.size, 0, "根节点的 id / data-* / role / aria-* / tabindex 应全部剥除");
  assert.equal(root._classes.has("m-sheet"), true, "保留视觉样式类");
  assert.equal(root._classes.has("m-scrim"), false);
  assert.equal(root._classes.has("send-overlay"), false);
  assert.equal(root._classes.has("mat-modal-backdrop"), false);
  assert.equal(pwdInput._attrs.has("id"), false);
  assert.equal(pwdInput._attrs.has("name"), false);
  assert.equal(pwdInput._attrs.has("data-testid"), false);
  assert.equal(pwdInput.value, "", "密码值必须被彻底清空");
  assert.equal(scriptEl.removed, true, "script 节点必须被移除");
});

test("RollingNumber diffRollingChars 只滚变化数字位，位数/文字变化直接换且 SSR 保留真实文本", async () => {
  const server = await getViteSsrServer();
  const { RollingNumber, diffRollingChars } = await server.ssrLoadModule("/src/ui/RollingNumber.jsx");

  // 仅个位变：37% -> 38%
  const pct = diffRollingChars("37%", "38%");
  assert.equal(pct.length, 3);
  assert.deepEqual(pct.map((s) => s.changed), [false, true, false]);
  assert.equal(pct[1].prev, "7");
  assert.equal(pct[1].next, "8");

  // 剩余时间：01:00 -> 00:59，前缀和冒号静止
  const rem = diffRollingChars("剩余约 01:00", "剩余约 00:59");
  assert.ok(rem);
  assert.deepEqual(
    rem.filter((s) => s.changed).map((s) => `${s.prev}->${s.next}`),
    ["1->0", "0->5", "0->9"],
  );

  // 位数变化或文字变化直接换（返回 null）
  assert.equal(diffRollingChars("9%", "10%"), null, "位数变化直接换");
  assert.equal(diffRollingChars("37%", "进度未知"), null, "切到进度未知直接换");
  assert.equal(diffRollingChars("进度未知", "剩余时间"), null, "非数字等长文字也不滚");
  assert.equal(diffRollingChars("37%", "37%"), null, "未变化不滚");

  // SSR 输出只含一份真实文本
  const html = renderToStaticMarkup(
    React.createElement(RollingNumber, { as: "b", id: "p0", text: "37%", direction: "up" }),
  );
  assert.match(html, /^<b class="m-roll m-num" id="p0"><span class="m-roll-real">37%<\/span><\/b>$/);
});

test("createSpring 支持继承初速度掉头，且胶囊停靠布局在各视口不出屏不压急停", () => {
  // 带负向初速度掉头展开：先平滑刹住收起惯性再回升到 1
  const clock = createFakeClock();
  const values = [];
  const s = createSpring({
    initial: 0.5,
    initialVelocity: -4.5,
    onUpdate: (v) => values.push(v),
    raf: clock.raf,
    caf: clock.caf,
    now: clock.now,
    isReducedMotion: () => false,
  });
  s.go(1, SPRING_PRESETS.capsuleOpen);
  clock.stepFrame(16);
  assert.ok(values[0] < 0.5 && values[0] > 0.35, `负初速度首帧应先顺势略降再刹车 (${values[0]})`);
  for (let i = 0; i < 90 && s.isRunning(); i += 1) clock.stepFrame(16);
  assert.equal(s.getValue(), 1, "最终应精确落位到 1");

  // 1. 电脑 1440×900：右缘、上缘对齐胶囊，不压右侧急停
  const estopDesk = { left: 1328, top: 13, right: 1416, bottom: 51, width: 88, height: 38 };
  const capDesk = { left: 1180, top: 13, right: 1318, bottom: 47, width: 138, height: 34, radius: 17 };
  const desk1440 = computeCapsuleDockLayout({
    originRect: capDesk,
    estopRect: estopDesk,
    viewport: { width: 1440, height: 900 },
    isPhone: false,
    isPhoneLandscape: false,
    size: "np",
  });
  assert.equal(desk1440.mode, "desktop");
  assert.equal(desk1440.width, 454);
  assert.equal(desk1440.top, 13);
  assert.equal(desk1440.left + desk1440.width, 1318, "右缘应精准对齐胶囊右缘");
  assert.ok(desk1440.left + desk1440.width <= estopDesk.left - 8, "电脑端不得压到右侧急停");

  // 2. 电脑 960×640 双任务（md=568）：放得下且不出左屏、不压急停
  const estop960 = { left: 856, top: 13, right: 944, bottom: 51, width: 88, height: 38 };
  const cap960 = { left: 710, top: 13, right: 848, bottom: 47, width: 138, height: 34, radius: 17 };
  const desk960 = computeCapsuleDockLayout({
    originRect: cap960,
    estopRect: estop960,
    viewport: { width: 960, height: 640 },
    size: "md",
  });
  assert.ok(desk960.left >= 14 && desk960.left + desk960.width <= estop960.left - 8);
  assert.ok(desk960.top + desk960.maxHeight <= 640 - 14);

  // 3. 电脑极窄 520×640：急停左边放不下整宽，自动退到急停下方且不越界
  const estopNarrow = { left: 416, top: 13, right: 504, bottom: 51, width: 88, height: 38 };
  const capNarrow = { left: 270, top: 13, right: 408, bottom: 47, width: 138, height: 34, radius: 17 };
  const deskNarrow = computeCapsuleDockLayout({
    originRect: capNarrow,
    estopRect: estopNarrow,
    viewport: { width: 520, height: 640 },
    size: "md",
  });
  assert.ok(deskNarrow.top >= estopNarrow.bottom + 8, "放不下时必须下移到急停安全线下方");
  assert.ok(deskNarrow.left >= 14 && deskNarrow.left + deskNarrow.width <= 520 - 14, "不得越出左右视口");

  // 4. 手机竖屏 390 / 360：左右各留 14px，严格低于急停
  for (const vw of [390, 360]) {
    const estopPhone = { left: vw - 104, top: 6, right: vw - 16, bottom: 50, width: 88, height: 44 };
    const capPhone = { left: 16, top: 54, right: 150, bottom: 84, width: 134, height: 30, radius: 15 };
    const phoneLayout = computeCapsuleDockLayout({
      originRect: capPhone,
      estopRect: estopPhone,
      viewport: { width: vw, height: 844 },
      isPhone: true,
      isPhoneLandscape: false,
      size: "np",
    });
    assert.equal(phoneLayout.mode, "phone");
    assert.equal(phoneLayout.left, 14);
    assert.equal(phoneLayout.width, vw - 28);
    assert.ok(phoneLayout.top >= estopPhone.bottom + 8, "手机竖屏顶部不得压到急停");
  }

  // 4b. 竖放平板 820×1180：限宽不贴满整屏，贴近状态胶囊且严格低于急停
  const estopTab = { left: 712, top: 6, right: 800, bottom: 50, width: 88, height: 44 };
  const capTab = { left: 20, top: 58, right: 160, bottom: 102, width: 140, height: 44, radius: 10 };
  const tabLayout = computeCapsuleDockLayout({
    originRect: capTab,
    estopRect: estopTab,
    viewport: { width: 820, height: 1180 },
    isPhone: true,
    isPhoneLandscape: false,
    isTablet: true,
    size: "np",
  });
  assert.equal(tabLayout.mode, "phone");
  assert.equal(tabLayout.width, 454, "竖放平板单任务面板按 np 宽度限宽，不拉成 792px 全宽");
  assert.equal(tabLayout.left, 20, "对齐左侧状态胶囊");
  assert.ok(tabLayout.top >= estopTab.bottom + 8, "竖放平板顶部不得压到急停");

  // 5. 手机横屏与不可见胶囊均返回 null（退回普通弹层）
  assert.equal(computeCapsuleDockLayout({
    originRect: capDesk,
    viewport: { width: 844, height: 390 },
    isPhone: true,
    isPhoneLandscape: true,
  }), null);
  assert.equal(computeCapsuleDockLayout({
    originRect: { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 },
    viewport: { width: 1440, height: 900 },
  }), null);

  // 6. 帧插值在过冲（v=1.02）时亦绝不向右压急停，且内容完整落入外壳框内
  const overFrame = computeCapsuleMorphFrame({
    from: capDesk,
    to: { left: desk1440.left, top: desk1440.top, width: desk1440.width, height: 640, radius: 22 },
    v: 1.02,
    viewport: { width: 1440, height: 900 },
    estopRect: estopDesk,
  });
  assert.ok(overFrame.left + overFrame.width <= estopDesk.left - 8, "弹性过冲瞬间右缘也不得侵入急停");
  assert.ok(overFrame.contentScale * 640 <= overFrame.height + 0.5, "内容缩放后高度绝不超过外壳框");
});
