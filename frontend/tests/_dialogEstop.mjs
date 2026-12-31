// 弹窗打开时的急停（2026-12-24，融合技术书 r135）：顶栏急停被任何弹窗、抽屉或浮层盖住时，最上层都有且只有一个能点的急停；
// 按下后真的发出急停请求，等待确认的发送 / 走边框 / 审批视为放弃，填表弹窗保留内容，急停结果看得见。
// 由 dialog-estop（手机弹窗）、dialog-estop-desktop（电脑弹窗）、dialog-estop-press（按下过程与结果）三个文件分头跑
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { PHONES, estopReply, openApp, openAppEnv } from "./_appFixture.mjs";

const shotDir = process.env.MOBILE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const now = () => Math.floor(Date.now() / 1000);
const APPROVAL = () => ({
  approval_id: "ap-1", status: "pending", created_at: now(), kind: "workflow_confirm_send", target_record: "wf-ap",
  source: "gateway", digest: "d".repeat(64), summary: "开始加工", expires_at: now() + 120, target: {},
});
export const isMotion = ({ path: p, body }) =>
  p === "/api/device/framing"
  || p === "/api/device/pointer-fire"
  || /\/approve$/.test(p)
  || p === "/api/material-lab/send"
  || (p === "/api/workflow" && ["confirm_send", "resume"].includes(body.action))
  || (p === "/api/safe-action" && body.action !== "emergency_stop");
export const isEstop = ({ path: p, body }) => p === "/api/safe-action" && body.action === "emergency_stop";

export const dialog = (page) => page.locator('[data-testid="app-dialog"]');
const preview = async (page) => {
  await deviceConnected(page);
  await page.locator("#draw-dock-send-btn:enabled").filter({ hasText: "开始雕刻" }).waitFor({ timeout: 8000 });
};
export const calculate = async (page) => {
  await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  await page.getByTestId("make-primary-btn").filter({ hasText: "开始雕刻" }).waitFor();
};
const openTwinSheet = async (page) => {
  if (await page.locator('[data-split="true"]').count()) {
    await page.goto(new URL("/twin", page.url()).href, { waitUntil: "domcontentloaded" });
    await page.locator("#nav-estop").waitFor({ timeout: 20_000 });
    return;
  }
  await page.locator('[data-testid="device-entry-twin"]').click();
};
/** 等顶栏显示机器已连上再按急停；不等的话测到的是“没连机器”那条路。 */
const deviceConnected = (page) => page.getByText(/雕刻机已连接|正在雕刻/).first().waitFor({ timeout: 8_000 });

const RESUMABLE_CANCEL_40 = (st) => [
  st.workflow("wf-stop-40", {
    status: "cancelled",
    display_name: "断点名牌",
    input: { text: "断点名牌", material: "椴木", thickness_mm: 3, origin: "center" },
    send_result: {
      can_resume: true,
      resume_boundary_source: "device_hold_ln",
      resumable_from_line: 39,
      lines_completed: 39,
      lines_sent: 40,
      total_lines: 100,
      mode: "network",
      target: "192.0.2.10:23",
    },
  }),
];

export const env = await openAppEnv();

/** 每种弹窗：怎么打开、弹窗本体、急停后应当消失（abandon）还是留着并保留内容（keep）。在原 13 种基础上新增首页三种创作弹层、开刻确认、续刻确认与试刻弹层，场景只增不减。 */
export const CASES = [
  {
    name: "send-confirm", path: "/draw", box: "#draw-confirm", close: "#draw-confirm-cancel", after: "abandon",
    open: async (page) => { await preview(page); await page.locator("#draw-dock-send-btn").click(); },
  },
  {
    name: "draw-framing", path: "/draw", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => { await preview(page); await page.locator("#draw-frame").click(); },
  },
  {
    name: "ai-generate", path: "/draw", box: "#draw-ai-modal", close: 'button[aria-label="关闭 AI 生图"]', after: "keep",
    open: async (page) => { await page.locator("#draw-ai-generate-btn").click(); await page.locator("#draw-ai-prompt").fill("柴犬"); },
    kept: async (page) => assert.equal(await page.locator("#draw-ai-prompt").inputValue(), "柴犬"),
  },
  {
    name: "connection", path: "/", box: "#device-connection-modal", close: "#device-conn-close", after: "keep",
    open: async (page) => { await page.locator("#nav-hardware-status").click(); await page.locator("#conn-telnet-port").fill("24"); },
    kept: async (page) => assert.equal(await page.locator("#conn-telnet-port").inputValue(), "24"),
  },
  {
    name: "twin-sheet", path: "/device", emptyRecent: true, box: '[data-testid="twin-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: openTwinSheet,
  },
  {
    name: "material", path: "/material-lab", box: '[data-testid="add-material-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: async (page) => {
      await page.locator('[data-testid="materials-add-btn"]:enabled').click();
      await page.locator('[data-testid="add-material-name"]').fill("胡桃木");
    },
    kept: async (page) => assert.equal(await page.locator('[data-testid="add-material-name"]').inputValue(), "胡桃木"),
  },
  {
    name: "make-text", path: "/", box: '[data-testid="make-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: async (page) => {
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-text-input"]').fill("急停保留草稿");
    },
    kept: async (page) => assert.equal(await page.locator('[data-testid="make-text-input"]').inputValue(), "急停保留草稿"),
  },
  {
    name: "make-image", path: "/", box: '[data-testid="make-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: async (page) => {
      await page.locator('[data-testid="home-make-image"]').click();
      await page.locator('[data-make-tool="image"]').waitFor();
    },
  },
  {
    name: "make-file", path: "/", box: '[data-testid="make-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: async (page) => {
      await page.locator('[data-testid="home-make-gcode"]').click();
      await page.locator('[data-make-tool="file"]').waitFor();
    },
  },
  {
    name: "make-send-confirm", path: "/", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await deviceConnected(page);
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      const btn = page.locator('[data-testid="make-primary-btn"]:enabled').filter({ hasText: "开始雕刻" });
      await btn.waitFor();
      await btn.click();
    },
  },
  {
    name: "home-resume-confirm", path: "/", resumable: true, box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await deviceConnected(page);
      const banner = page.locator('[data-testid="home-banner"][data-banner-kind="stopped"]');
      await banner.waitFor();
      await banner.getByRole("button", { name: "接着刻" }).click();
      await page.locator('[data-testid="app-dialog"]').filter({ hasText: /第 40/ }).waitFor();
    },
  },
  {
    name: "test-burn", path: "/material-lab", box: '[data-testid="test-burn-sheet"]', close: ".m-sb .m-link", after: "keep",
    open: async (page) => {
      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await page.locator('[data-testid="material-detail-test-btn"]').click();
    },
  },
  {
    name: "auth", path: "/settings", kinds: ["local"], box: "#auth-modal", close: '[aria-label="关闭"]', after: "keep",
    open: async (page) => { await page.locator("#nav-auth").click(); await page.locator("#auth-code-input").fill("1234"); },
    kept: async (page) => assert.match(await page.locator("#auth-code-input").inputValue(), /1234/),
  },
  {
    name: "home-framing", path: "/?p=workbench&tool=text", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await calculate(page);
      await page.getByTestId("make-framing-btn").dispatchEvent("click");
    },
  },
  {
    name: "home-send", path: "/?p=workbench&tool=text", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await calculate(page);
      await page.getByTestId("make-primary-btn").dispatchEvent("click");
    },
  },
  {
    name: "close-window", path: "/", kinds: ["desktop"], box: "#close-confirm", close: '[aria-label="关闭"]', after: "keep",
    open: (page) => page.evaluate(() => window.dispatchEvent(new Event("moss:close-requested"))),
  },
  {
    name: "key-drawer", path: "/settings/ai", kinds: ["desktop"], box: '[data-testid="key-manager-drawer-root"]', close: '[aria-label="关闭抽屉"]', after: "keep",
    open: async (page) => { await page.evaluate(async () => (await import("/src/shared/ai/aiRegistryStore.js")).openKeyManagerDrawer()); },
  },
  {
    name: "voice-device-allow", path: "/", kinds: ["desktop"], box: "#voice-device-allow-modal", close: "#voice-device-allow-close", after: "keep",
    open: (page) => page.evaluate(() => window.dispatchEvent(new CustomEvent("moss:voice-builtin-status", {
      detail: { status: { devices: [{ device_id: "aa:bb:01", status: "pending", name: "", model: "test-board", first_seen: 1, last_seen: Math.floor(Date.now() / 1000) }] } },
    }))),
  },
  {
    name: "approval", path: "/", kinds: ["desktop"], approvals: () => [APPROVAL()], box: "#approval-card", close: "#approval-dismiss", after: "abandon",
    open: async (page) => { await page.locator('#approval-card input[type="checkbox"]').check(); },
  },
  {
    name: "ai-preview", path: "/", kinds: ["desktop"], recent: true, box: "#ai-preview-card", close: "#ai-preview-close", after: "abandon",
    open: async (page) => { await page.locator('#ai-preview-card input[type="checkbox"]').check(); },
  },
];

/** 检查按钮中心与四角（内缩 8px）是否全部在屏内且直接点得到。 */
const inspectFivePoints = (page, selector) => page.evaluate((sel) => {
  const el = document.querySelector(sel);
  if (!el) return { found: false, ok: false, rect: null };
  const r = el.getBoundingClientRect();
  const inset = Math.min(8, r.width / 4, r.height / 4);
  const points = [
    [r.left + r.width / 2, r.top + r.height / 2],
    [r.left + inset, r.top + inset],
    [r.right - inset, r.top + inset],
    [r.left + inset, r.bottom - inset],
    [r.right - inset, r.bottom - inset],
  ];
  const inside = r.left >= 0 && r.top >= 0 && r.right <= innerWidth + 1 && r.bottom <= innerHeight + 1;
  const hits = points.map(([x, y]) => {
    const top = document.elementFromPoint(x, y);
    return Boolean(top) && el.contains(top);
  });
  return { found: true, inside, ok: inside && hits.every(Boolean), hits, rect: [r.left, r.top, r.right, r.bottom].map(Math.round) };
}, selector);

/** 可点的急停有几个、中心与四角是否全可点、弹窗本体与关闭按钮是否压着急停、是否伸出屏幕。 */
const inspect = (page, box, close) => page.evaluate(({ box, close }) => {
  const reachable = (el) => {
    const r = el.getBoundingClientRect();
    const [x, y] = [r.x + r.width / 2, r.y + r.height / 2];
    return x > 0 && y > 0 && x < innerWidth && y < innerHeight && el.contains(document.elementFromPoint(x, y));
  };
  const fivePointsOk = (el) => {
    const r = el.getBoundingClientRect();
    const inset = Math.min(8, r.width / 4, r.height / 4);
    const pts = [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + inset, r.top + inset],
      [r.right - inset, r.top + inset],
      [r.left + inset, r.bottom - inset],
      [r.right - inset, r.bottom - inset],
    ];
    return pts.every(([x, y]) => {
      if (x <= 0 || y <= 0 || x >= innerWidth || y >= innerHeight) return false;
      const top = document.elementFromPoint(x, y);
      return Boolean(top) && el.contains(top);
    });
  };
  const estops = [...document.querySelectorAll("#nav-estop, #app-dialog-estop, #send-estop")].filter(reachable);
  const rect = estops[0]?.getBoundingClientRect();
  const overlaps = (el) => {
    const r = el?.getBoundingClientRect();
    return Boolean(r && rect && r.left < rect.right && r.right > rect.left && r.top < rect.bottom && r.bottom > rect.top);
  };
  const boxEl = [...document.querySelectorAll(box)].at(-1);
  const b = boxEl.getBoundingClientRect();
  return {
    estops: estops.map((el) => el.id),
    fivePointsOk: estops.length === 1 && fivePointsOk(estops[0]),
    overlap: overlaps(boxEl),
    closeOk: close ? [...boxEl.querySelectorAll(close)].some(reachable) : true,
    inside: b.left >= 0 && b.right <= innerWidth + 1 && b.top >= 0 && b.bottom <= innerHeight + 1,
    box: [b.left, b.top, b.right, b.bottom].map(Math.round),
  };
}, { box, close });

export async function runCase(env, item, kind, vpName, viewport) {
  const label = `${item.name} @ ${vpName}`;
  const recent = item.emptyRecent ? [] : null;
  const app = await openApp(env, { kind, viewport, approvals: item.approvals?.() || [], recent });
  const { page, st, context, open } = app;
  if (item.recent) st.recent = [st.workflow("wf-ai", { origin: "voice", created_at: now() + 5, updated_at: now() + 5 })];
  if (item.resumable) st.recent = RESUMABLE_CANCEL_40(st);
  try {
    await open(item.path);
    await item.open(page);
    await page.locator(item.box).last().waitFor();
    await page.waitForTimeout(250);
    const view = await inspect(page, item.box, item.close);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, `estop-${item.name}-${vpName}.png`) });
    assert.equal(view.estops.length, 1, `${label}：最上层有且只有一个能点的急停，实际 ${JSON.stringify(view.estops)}`);
    assert.ok(
      view.estops[0] === "nav-estop" || view.estops[0] === "app-dialog-estop",
      `${label}：唯一可点急停必为顶栏急停或补位急停，实际 ${view.estops[0]}`,
    );
    assert.equal(view.fivePointsOk, true, `${label}：急停中心与四角全部直接可点`);
    assert.equal(view.overlap, false, `${label}：弹窗不压急停 ${view.box}`);
    assert.ok(view.closeOk, `${label}：关闭按钮可点`);
    assert.ok(view.inside, `${label}：弹窗完整留在屏幕内 ${view.box}`);

    const before = st.posts.length;
    await page.locator(`#${view.estops[0]}`).click();
    const result = dialog(page).filter({ hasText: /急停|停止/ });
    await result.waitFor({ timeout: 6_000 });
    const top = await result.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
    assert.ok(top, `${label}：急停结果在最上层看得见`);
    const posts = st.posts.slice(before);
    assert.ok(posts.some(isEstop), `${label}：按下即发出急停请求`);
    assert.deepEqual(posts.filter(isMotion), [], `${label}：没有继续发送`);
    while (await dialog(page).count()) {
      await page.keyboard.press("Escape");
      await page.waitForTimeout(60);
    }
    if (item.after === "abandon") {
      assert.equal(await page.locator(item.box).count(), 0, `${label}：等待确认的弹窗已收起`);
    } else {
      assert.ok(await page.locator(item.box).last().isVisible(), `${label}：弹窗还在`);
      await item.kept?.(page);
    }
    await page.waitForTimeout(200);
    assert.deepEqual(st.posts.slice(before).filter(isMotion), [], `${label}：收起后仍没有发送`);
    assert.deepEqual(st.errors, [], `${label}：页面无异常`);
  } finally {
    await context.close();
  }
}

/** 展开的下拉菜单盖住急停：菜单按下就收起，补位按钮必须撑到松手，这一下才算数，而且只算一次。 */
export async function dropdownCoversEstop(pointer) {
  const { page, st, context, open } = await openApp(env, {
    kind: pointer === "touch" ? "remote" : "desktop",
    viewport: pointer === "touch" ? PHONES.tablet : { width: 1440, height: 900 },
  });
  try {
    await open("/");
    await page.locator("#nav-hardware-status").click();
    await page.locator("#conn-channel-serial").click();
    await page.evaluate(() => {
      window.presses = 0;
      window.addEventListener("moss:estop-pressed", () => { window.presses += 1; });
    });
    const cover = async () => {
      const select = page.locator("#conn-baudrate");
      // 聚焦引起的滚动会收起菜单，先滚到位
      await select.focus();
      await page.waitForTimeout(150);
      await select.dispatchEvent("mousedown", { button: 0, bubbles: true });
      const popover = page.locator(".ob-select-popover");
      await popover.waitFor();
      // 菜单位置随页面布局变，这里直接把它挪到急停上面
      await popover.evaluate((el) => {
        const r = document.getElementById("nav-estop").getBoundingClientRect();
        el.style.cssText = `left:${r.left - 20}px;top:${r.top - 5}px;width:${r.width + 40}px;height:200px;max-height:none;`;
      });
      await page.locator("#app-dialog-estop").waitFor();
      return page.locator("#app-dialog-estop").boundingBox();
    };
    let box = await cover();
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    if (pointer === "mouse") {
      // 按下后拖到别处再松手：与普通按钮一样不触发，松手后补位随菜单一起撤掉
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.locator(".ob-select-popover").waitFor({ state: "detached" });
      await page.waitForTimeout(150);
      const heldBox = await page.locator("#app-dialog-estop").boundingBox();
      // 悬停样式自带 1px 上浮
      assert.ok(Math.abs(heldBox.x - box.x) < 1.5 && Math.abs(heldBox.y - box.y) < 1.5, `按住期间补位按钮不消失、不移位 ${JSON.stringify([box, heldBox])}`);
      await page.mouse.move(x, y + 300);
      await page.mouse.up();
      await page.locator("#app-dialog-estop").waitFor({ state: "detached" });
      assert.equal(await page.evaluate(() => window.presses), 0, "拖离后松手不触发急停");
      box = await cover();
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.waitForTimeout(120);
      await page.mouse.up();
    } else {
      await page.touchscreen.tap(x, y);
    }
    await dialog(page).filter({ hasText: /急停|停止/ }).waitFor();
    assert.ok(st.posts.some(isEstop), `${pointer}：第一次按下就发出急停`);
    assert.equal(await page.evaluate(() => window.presses), 1, `${pointer}：一次按下只触发一次急停`);
    assert.equal(await page.locator(".ob-select-popover").count(), 0);
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 一根手指按住补位急停，另一根手指碰到别处再抬起：按钮不消失，先按的手指松开后只触发一次。 */
export async function secondFingerDoesNotCancel() {
  const { page, st, context, open } = await openApp(env, { viewport: PHONES.tablet });
  try {
    await open("/");
    await page.evaluate(() => {
      window.presses = 0;
      window.addEventListener("moss:estop-pressed", () => { window.presses += 1; });
      const mask = document.createElement("div");
      mask.id = "closes-on-press";
      mask.style.cssText = "position:fixed;inset:0;z-index:99999;background:#000";
      mask.addEventListener("touchstart", () => mask.remove());
      document.body.append(mask);
    });
    const proxy = page.locator("#app-dialog-estop");
    await proxy.waitFor();
    const box = await proxy.boundingBox();
    const first = { x: box.x + box.width / 2, y: box.y + box.height / 2, id: 1 };
    const second = { x: 200, y: 700, id: 2 };
    const cdp = await context.newCDPSession(page);
    const touch = (type, touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
    await touch("touchStart", [first]);
    await touch("touchStart", [first, second]);
    await page.locator("#closes-on-press").waitFor({ state: "detached" });
    await page.waitForTimeout(150);
    assert.equal(await proxy.count(), 1, "第二根手指碰别处，补位按钮还在");
    // touchEnd 里列的是抬起的手指
    await touch("touchEnd", [second]);
    await page.waitForTimeout(500);
    assert.equal(await proxy.count(), 1, "第二根手指抬起，补位按钮还在");
    await touch("touchEnd", [first]);
    await dialog(page).filter({ hasText: /急停|停止/ }).waitFor({ timeout: 3_000 });
    await page.waitForTimeout(500);
    assert.equal(await page.evaluate(() => window.presses), 1, "两指同按只触发一次急停");
    assert.ok(st.posts.some(isEstop));
  } finally {
    await context.close();
  }
}

/** 没有弹窗时按顶栏急停：另有手指按着屏幕、按得久都算数，普通轻点只算一次，滑出按钮再松手不算。 */
export async function topbarEstopByTouch() {
  const { page, st, context, open } = await openApp(env, { viewport: PHONES.portrait });
  try {
    await open("/");
    await page.evaluate(() => {
      window.presses = 0;
      window.addEventListener("moss:estop-pressed", () => { window.presses += 1; });
    });
    const box = await page.locator("#nav-estop").boundingBox();
    const thumb = { x: 6, y: 500, id: 1 };
    const finger = { x: box.x + box.width / 2, y: box.y + box.height / 2, id: 2 };
    const cdp = await context.newCDPSession(page);
    const touch = (type, touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
    const presses = async () => {
      await page.waitForTimeout(500);
      const count = await page.evaluate(() => { const n = window.presses; window.presses = 0; return n; });
      await page.keyboard.press("Escape");
      await dialog(page).waitFor({ state: "detached" });
      return count;
    };

    await touch("touchStart", [thumb]);
    await touch("touchStart", [thumb, finger]);
    await touch("touchEnd", [finger]);
    await touch("touchEnd", [thumb]);
    assert.equal(await presses(), 1, "拇指搭着屏幕时，按急停照样触发");
    assert.ok(st.posts.some(isEstop));

    await touch("touchStart", [finger]);
    await page.waitForTimeout(1_200);
    await touch("touchEnd", [finger]);
    assert.equal(await presses(), 1, "按得久也触发");
    // 桌面 Chromium 的模拟触摸不会长按选字，安卓会，并因此取消触摸；这里只能核对样式
    assert.equal(await page.locator("#nav-estop").evaluate((el) => getComputedStyle(el).userSelect), "none", "长按急停不选中文字");

    await page.touchscreen.tap(finger.x, finger.y);
    assert.equal(await presses(), 1, "普通轻点只触发一次");

    await touch("touchStart", [finger]);
    await touch("touchMove", [{ ...finger, y: finger.y + 300 }]);
    await touch("touchEnd", [{ ...finger, y: finger.y + 300 }]);
    assert.equal(await presses(), 0, "滑出按钮再松手不触发");
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 没有任何设备可停、后端又迟迟没回：先提示用实体急停，结果回来再顶替，并说明失败原因。 */
export async function unknownTargetWarnsImmediately() {
  let release;
  const hold = new Promise((resolve) => { release = resolve; });
  const { page, st, context, open } = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 }, connected: false,
    handler: async (p, body) => {
      // 假后端默认一握手就算连上；这里要的是真没连着机器
      if (p === "/api/connection/check") return { connected: false, network_connected: false, summary: "未连接" };
      if (!isEstop({ path: p, body })) return null;
      await hold;
      return { httpStatus: 400, body: { success: false, result: "没有可用的设备地址", targets: [] } };
    },
  });
  try {
    await open("/settings/advanced");
    await page.waitForTimeout(500);
    await page.locator("#nav-estop").waitFor({ state: "visible" });
    const began = Date.now();
    await page.locator("#nav-estop").click();
    // Playwright locator.waitFor 的退避间隔会跳到 500ms，弹窗已挂出却多等 300~500ms；
    // 先用 50ms 轮询感知可见并立刻停表，再用 locator.waitFor 复核可见态，不放宽 < 1500ms 安全断言。
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="app-dialog"]');
      if (!el || !el.textContent?.includes("请立即使用实体急停")) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== "hidden";
    }, null, { timeout: 2_000, polling: 50 });
    const elapsed = Date.now() - began;
    await dialog(page).filter({ hasText: "请立即使用实体急停" }).waitFor({ timeout: 2_000 });
    assert.ok(elapsed < 1_500, `请求挂着也要很快提示（实测 ${elapsed}ms）`);
    assert.equal(st.posts.filter(isEstop).length, 1, "请求按下就发了，只发一次");
    assert.equal(await dialog(page).filter({ hasText: "没有可用的设备地址" }).count(), 0);
    release();
    const final = dialog(page).filter({ hasText: "没有可用的设备地址" });
    await final.waitFor({ timeout: 2_000 });
    assert.match(await final.innerText(), /实体急停/);
    await page.keyboard.press("Escape");
    await page.waitForTimeout(150);
    assert.equal(await dialog(page).count(), 0, "先前的提示已被顶替，没有排在后面");
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 按下立刻发，不等任务查询；机器没回音时马上提示用实体急停，结果回来再顶替。 */
export async function connectedDeviceStopsAtOnce() {
  let release;
  const hold = new Promise((resolve) => { release = resolve; });
  let lookupHeld = false;
  const { page, st, context, open } = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
    handler: async (p, body) => {
      if (p === "/api/jobs/stop-targets" && lookupHeld) await hold;
      if (!isEstop({ path: p, body })) return null;
      await hold;
      return null;
    },
  });
  try {
    await open("/voice");
    await deviceConnected(page);
    lookupHeld = true;
    await page.locator("#nav-estop").click();
    await page.waitForTimeout(300);
    const stops = st.posts.filter(isEstop);
    assert.equal(stops.length, 1, "任务查询还没返回，急停已经发出");
    assert.equal(stops[0].body.host, undefined, "停哪台由后端决定");
    const waiting = dialog(page).filter({ hasText: "还没有收到回音" });
    await waiting.waitFor({ timeout: 1_500 });
    assert.match(await waiting.innerText(), /请立即使用实体急停/);
    release();
    await dialog(page).filter({ hasText: "已发送急停" }).waitFor({ timeout: 2_000 });
    assert.equal(await waiting.count(), 0, "结果到了就撤掉等待提示");
    assert.deepEqual(st.errors, []);
  } finally {
    release();
    await context.close();
  }
}

/** 上一次还没返回时再按：立即再发一次，返回后不再多发。 */
export async function pressWhileStoppingJobIsResent() {
  let release;
  const hold = new Promise((resolve) => { release = resolve; });
  const { page, st, context, open } = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
    handler: async (p, body) => {
      if (p === "/api/jobs/stop-targets") {
        return { jobs: [{ job_id: "job-1", state: "running", target: "192.0.2.10:23" }] };
      }
      if (isEstop({ path: p, body })) await hold;
      return null;
    },
  });
  const stops = () => st.posts.filter(isEstop).length;
  try {
    await open("/settings/advanced");
    // 夹具只给 job_id，无法断定是雕刻。等到这条设备操作出现再按急停。
    await page.locator("#nav-hardware-status").filter({ hasText: "设备操作中" }).waitFor({ timeout: 8_000 });
    await page.locator('#job-progress-dock [title="任务标识：job-1"]').waitFor();
    await page.locator("#nav-estop").click();
    await page.waitForTimeout(200);
    assert.equal(stops(), 1);
    await page.locator("#nav-estop, #app-dialog-estop").last().click();
    await page.waitForTimeout(200);
    assert.equal(stops(), 2, "每按一次都立即发一次，不受上一次是否返回影响");
    release();
    await page.waitForTimeout(700);
    assert.equal(stops(), 2, "返回后不再多发");
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 看到结果的同一刻再按一次：关掉结果后不得再冒出“还没有返回”。 */
export async function noStaleWaitingNotice() {
  const { page, st, context, open } = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
  });
  try {
    await open("/");
    await page.waitForTimeout(500);
    // 第二次按下在页面里紧跟着结果发出，不受测试工具的等待影响
    await page.evaluate(() => {
      const watch = new MutationObserver(() => {
        if (!document.querySelector('[data-testid="app-dialog"]')?.innerText.includes("已发送急停")) return;
        watch.disconnect();
        document.getElementById("nav-estop").click();
      });
      watch.observe(document.body, { childList: true, subtree: true });
    });
    await page.locator("#nav-estop").click();
    const sent = dialog(page).filter({ hasText: "已发送急停" });
    await sent.waitFor({ timeout: 3_000 });
    await page.waitForTimeout(1_200);
    assert.ok(await sent.isVisible(), "真实结果还在");
    for (let i = 0; i < 4 && await dialog(page).count(); i += 1) {
      assert.equal(await dialog(page).filter({ hasText: "还没有返回" }).count(), 0, "请求都返回了，不得再说还没有返回");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(120);
    }
    assert.equal(await dialog(page).count(), 0);
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 急停没停住的提示不能被下一次按下清掉；上一次请求没返回时再按，明说还没停。 */
export async function estopResultsSurviveAnotherPress() {
  let reply = null;
  const failed = estopReply(false, "串口已断开");
  const app = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
    handler: async (p, body) => (isEstop({ path: p, body }) ? await reply() : null),
  });
  const { page, st, context, open } = app;
  try {
    await open("/");
    await page.waitForTimeout(500);
    reply = async () => failed;
    await page.locator("#nav-estop").click();
    const failure = dialog(page).filter({ hasText: "串口已断开" });
    await failure.waitFor();
    // 第二次的请求挂着：旧的失败提示一直在
    let release;
    const hold = new Promise((resolve) => { release = resolve; });
    reply = async () => { await hold; return failed; };
    const sent = st.posts.filter(isEstop).length;
    await page.locator("#nav-estop, #app-dialog-estop").last().click();
    await page.waitForTimeout(400);
    assert.ok(await failure.isVisible(), "再按一次急停，失败提示仍在");
    assert.ok(st.posts.filter(isEstop).length > sent, "第二次按下照样发出急停");
    // 用户关掉旧提示，第二次仍没回音：继续提醒用实体急停；第三次按下，明说上一次还没返回
    await page.keyboard.press("Escape");
    await dialog(page).filter({ hasText: "还没有收到回音" }).waitFor({ timeout: 1_500 });
    const beforeThird = st.posts.filter(isEstop).length;
    await page.locator("#nav-estop, #app-dialog-estop").last().click();
    const waiting = dialog(page).filter({ hasText: "还没有返回" });
    await waiting.waitFor();
    assert.match(await waiting.innerText(), /实体急停/);
    release();
    await failure.waitFor();
    assert.equal(await waiting.count(), 0, "真正的结果顶替等待提示");
    await page.waitForTimeout(700);
    assert.ok(st.posts.filter(isEstop).length > beforeThird, "上一次没返回时再按，照样又发出一次急停");
    // 新的结果顶替旧的
    await page.waitForTimeout(300);
    reply = async () => null;
    await page.locator("#nav-estop, #app-dialog-estop").last().click();
    await dialog(page).filter({ hasText: "已发送急停" }).waitFor();
    await page.keyboard.press("Escape");
    await page.waitForTimeout(100);
    assert.equal(await dialog(page).count(), 0, "旧的失败提示已被新结果顶替，没有排在后面");
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 断点续雕确认后正在自动握手时按急停：握手成功也不续雕，重新确认后照常续雕。 */
export async function resumeHandshake() {
  const progress = { success: false, running: false, target: "192.0.2.10:23", lines_sent: 40, lines_completed: 40, resumable_from_line: 40, total_lines: 100, can_resume: true, resume_boundary_source: "device_hold_ln", mode: "network" };
  let release = null;
  const app = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
    connected: false,
    handler: async (p, body, st) => {
      if (p === "/api/workflow" && body.action === "recent") {
        return { workflows: body.include_drafts ? [] : [st.workflow("wf-stop-40", {
          status: "cancelled", updated_at: Math.floor(Date.now() / 1000),
          input: { text: "门牌", material: "椴木", thickness_mm: 3 }, send_result: progress,
        })] };
      }
      if (p === "/api/workflow" && body.action === "resume") {
        return { workflow_id: body.workflow_id, status: "sending", send_result: { running: true, target: progress.target, lines_sent: 40, total_lines: 100 } };
      }
      if (p === "/api/connection/check") {
        if (!release) return { connected: false, summary: "未连接" };
        await release.promise;
        st.connected = true;
        return { connected: true, network_connected: true, summary: "控制器已连接", machine_limits: {}, features: {}, capabilities: {} };
      }
      return null;
    },
  });
  const { page, st, context, open } = app;
  const isResume = ({ path: p, body }) => p === "/api/workflow" && body.action === "resume";
  try {
    await open("/");
    const resume = page.locator('[data-banner-kind="stopped"]').getByRole("button", { name: "接着刻" });
    await resume.waitFor();
    release = {};
    release.promise = new Promise((resolve) => { release.done = resolve; });
    const before = st.posts.length;
    await resume.click();
    await dialog(page).locator('[data-dialog-action="confirm"]').click();
    await page.waitForTimeout(200);
    assert.ok(st.posts.slice(before).some((post) => post.path === "/api/connection/check"), "续雕前正在自动握手");
    await page.locator("#nav-estop, #app-dialog-estop").last().click();
    release.done();
    await page.waitForTimeout(700);
    assert.deepEqual(st.posts.slice(before).filter(isMotion), [], "续雕握手期间按过急停，不再续雕");
    while (await dialog(page).count()) { await page.keyboard.press("Escape"); await page.waitForTimeout(60); }
    await resume.click();
    await dialog(page).locator('[data-dialog-action="confirm"]').click();
    await page.waitForTimeout(500);
    assert.equal(st.posts.slice(before).filter(isResume).length, 1, "重新确认后照常续雕");
    assert.deepEqual(st.errors, []);
  } finally {
    await context.close();
  }
}

/** 只靠改 style 显示出来的浮层也要补位；持续改 style 的动画不能让测量每帧都跑。 */
export async function styleOnlyOverlay() {
  const { page, context, open } = await openApp(env, { kind: "desktop", viewport: { width: 1440, height: 900 } });
  try {
    await open("/");
    await page.waitForTimeout(500);
    const proxy = page.locator("#app-dialog-estop");
    await page.evaluate(() => {
      const mask = document.createElement("div");
      mask.id = "style-overlay";
      mask.style.cssText = "display:none;position:fixed;inset:0;z-index:99999;background:#000";
      document.body.append(mask);
    });
    await page.waitForTimeout(200);
    assert.equal(await proxy.count(), 0);
    await page.evaluate(() => { document.getElementById("style-overlay").style.display = "block"; });
    await proxy.waitFor({ timeout: 1_000 });
    await page.evaluate(() => { document.getElementById("style-overlay").style.display = "none"; });
    await proxy.waitFor({ state: "detached", timeout: 1_000 });
    const cost = await page.evaluate(async () => {
      const original = document.elementsFromPoint.bind(document);
      const nav = document.getElementById("nav-estop");
      const rectOf = nav.getBoundingClientRect.bind(nav);
      let measures = 0;
      let spent = 0;
      let began = 0;
      nav.getBoundingClientRect = () => { measures += 1; began = performance.now(); return rectOf(); };
      document.elementsFromPoint = (x, y) => { const hit = original(x, y); spent += performance.now() - began; began = performance.now(); return hit; };
      const box = document.createElement("div");
      box.style.cssText = "position:fixed;left:0;bottom:0;width:4px;height:4px";
      (document.querySelector(".m-main") || document.body).append(box);
      const start = performance.now();
      let frames = 0;
      await new Promise((resolve) => {
        const step = () => {
          frames += 1;
          box.style.transform = `translateX(${frames % 50}px)`;
          if (performance.now() - start < 2_000) requestAnimationFrame(step); else resolve();
        };
        requestAnimationFrame(step);
      });
      const seconds = (performance.now() - start) / 1000;
      document.elementsFromPoint = original;
      delete nav.getBoundingClientRect;
      box.remove();
      return { frames, measures, msPerMeasure: spent / measures, msPerSecond: spent / seconds };
    });
    console.log(`style 动画开销：${JSON.stringify(cost)}`);
    assert.ok(cost.frames > 40 && cost.measures <= 24, `连续改 style 时每秒最多量 10 次左右：${JSON.stringify(cost)}`);
  } finally {
    await context.close();
  }
}

/** 新增安全矩阵：每个页签 × 每种窗口大小 × 手机横放 × 软键盘弹出时，急停中心与四角都点得到。 */
export async function allTabsAndViewportsEstopReachable() {
  const tabs = ["/", "/draw", "/material-lab", "/device", "/settings"];
  const configs = [
    { name: "desk-1440", kind: "desktop", viewport: { width: 1440, height: 900 } },
    { name: "desk-1280", kind: "desktop", viewport: { width: 1280, height: 760 } },
    { name: "desk-960", kind: "desktop", viewport: { width: 960, height: 640 } },
    { name: "phone-small", kind: "local", viewport: PHONES.small },
    { name: "phone-portrait", kind: "local", viewport: PHONES.portrait },
    { name: "phone-landscape", kind: "local", viewport: PHONES.landscape },
    { name: "phone-wide", kind: "local", viewport: PHONES.wide },
    { name: "tablet", kind: "local", viewport: PHONES.tablet },
  ];
  for (const cfg of configs) {
    const { page, st, context, open } = await openApp(env, { kind: cfg.kind, viewport: cfg.viewport });
    try {
      for (const tabPath of tabs) {
        await open(tabPath);
        await page.waitForTimeout(tabPath === "/draw" ? 300 : 120);
        const hit = await inspectFivePoints(page, "#nav-estop");
        assert.equal(
          hit.ok,
          true,
          `${cfg.name} ${tabPath}：急停中心与四角必须全部点得到 ${JSON.stringify(hit)}`,
        );
      }
      if (cfg.name === "phone-portrait") {
        await open("/material-lab");
        const field = page.getByTestId("materials-search-input");
        await field.click();
        await page.setViewportSize({ width: 390, height: 500 });
        await page.waitForFunction(() => document.documentElement.classList.contains("is-keyboard-open"), null, { timeout: 3_000 });
        const kbHit = await inspectFivePoints(page, "#nav-estop");
        assert.equal(kbHit.ok, true, `软键盘弹出时急停中心与四角必须全部点得到 ${JSON.stringify(kbHit)}`);
      }
      assert.deepEqual(st.errors, [], `${cfg.name}：页面无异常`);
    } finally {
      await context.close();
    }
  }
}

/** 跑完一组弹窗场景；`CASE=名字,名字` 只跑列出的弹窗。 */
export async function runCases(kind, viewports) {
  const only = process.env.CASE?.split(",");
  const jobs = CASES
    .filter((item) => (!only || only.includes(item.name)) && (item.kinds || ["local", "desktop"]).includes(kind))
    .flatMap((item) => viewports.map(([name, viewport]) => [item, kind, name, viewport]));
  const total = jobs.length;
  const failures = [];
  const worker = async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) {
      await runCase(env, ...job).catch((error) => failures.push(`${job[0].name} @ ${job[2]}: ${error.message.split("\n").slice(0, 6).join(" | ")}`));
    }
  };
  const workers = process.env.CI || process.env.GITHUB_ACTIONS ? 2 : 3;
  await Promise.all(Array.from({ length: workers }, worker));
  assert.deepEqual(failures, [], `${failures.length}/${total} 种弹窗场景未通过`);
  return total;
}
