// 弹窗打开时的急停（2026-12-24，融合技术书 r135）：顶栏急停被任何弹窗、抽屉或浮层盖住时，最上层都有且只有一个能点的急停；
// 按下后真的发出急停请求，等待确认的发送 / 走边框 / 审批视为放弃，填表弹窗保留内容，急停结果看得见。
// Run: node tests/dialog-estop.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { PHONES, openApp, openAppEnv } from "./_appFixture.mjs";

const shotDir = process.env.MOBILE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const now = () => Math.floor(Date.now() / 1000);
const APPROVAL = () => ({
  approval_id: "ap-1", status: "pending", created_at: now(), kind: "workflow_confirm_send", target_record: "wf-ap",
  source: "gateway", digest: "d".repeat(64), summary: "开始加工", expires_at: now() + 120, target: {},
});
const isMotion = ({ path: p, body }) =>
  p === "/api/device/framing"
  || /\/approve$/.test(p)
  || p === "/api/material-lab/send"
  || (p === "/api/workflow" && ["confirm_send", "resume"].includes(body.action))
  || (p === "/api/safe-action" && body.action !== "emergency_stop");
const isEstop = ({ path: p, body }) => p === "/api/safe-action" && body.action === "emergency_stop";

const dialog = (page) => page.locator('[data-testid="app-dialog"]');
/** 画布和材料还在载入时点生成会被判为过期，等它稳定下来再继续。 */
const preview = async (page) => {
  const ready = page.locator("#draw-dock-send-btn:enabled").filter({ hasText: "确认发送" });
  await page.waitForTimeout(800);
  for (let attempt = 0; attempt < 5; attempt += 1) {
    await page.locator("#draw-dock-preview-btn:enabled").click();
    await page.locator(".draw-drawer.is-open #draw-drawer-close").click();
    if (await ready.waitFor({ timeout: 1_500 }).then(() => true, () => false)) return;
  }
  throw new Error("画板预览没有就绪");
};
const calculate = async (page) => {
  await page.locator("select").filter({ hasText: "椴木" }).first().waitFor();
  const ready = page.locator("#wb-btn-framing:enabled");
  for (let attempt = 0; attempt < 5; attempt += 1) {
    await page.waitForTimeout(400);
    await page.getByRole("button", { name: /计算加工|重新生成/ }).first().click();
    // 点得太早时推荐参数还在路上，回来后预览会被判过期，再算一次即可
    if (await ready.waitFor({ timeout: 2_000 }).then(() => true, () => false)) {
      await page.waitForTimeout(300);
      if (await ready.count()) return;
    }
  }
  throw new Error("工作台预览没有就绪");
};
const openSettings = (page) => page.locator('#nav-settings, .ob-side-foot button:has-text("偏好设置")').first().click();

/** 每种弹窗：怎么打开、弹窗本体、急停后应当消失（abandon）还是留着并保留内容（keep）。 */
const CASES = [
  {
    name: "send-confirm", path: "/draw", box: ".send-confirm-dialog", close: ".icon-button", after: "abandon",
    open: async (page) => { await preview(page); await page.locator("#draw-dock-send-btn").click(); },
  },
  {
    name: "draw-framing", path: "/draw", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => { await preview(page); await page.locator("#draw-dock-framing-btn").click(); },
  },
  {
    name: "ai-generate", path: "/draw", box: "#draw-ai-modal", close: ".icon-button", after: "keep",
    open: async (page) => { await page.locator("#draw-ai-generate-btn").click(); await page.locator("#draw-ai-prompt").fill("柴犬"); },
    kept: async (page) => assert.equal(await page.locator("#draw-ai-prompt").inputValue(), "柴犬"),
  },
  {
    name: "connection", path: "/", box: "#device-connection-modal", close: "#device-conn-close", after: "keep",
    open: async (page) => { await page.locator("#nav-hardware-status").click(); await page.locator("#conn-telnet-port").fill("24"); },
    kept: async (page) => assert.equal(await page.locator("#conn-telnet-port").inputValue(), "24"),
  },
  {
    name: "settings", path: "/", box: ".settings-modal", close: ".mat-modal-close", after: "keep",
    open: openSettings,
  },
  {
    name: "material", path: "/material-lab", box: "#mat-modal .mat-modal", close: ".mat-modal-close", after: "keep",
    open: async (page) => { await page.locator('button[title="添加新材料到材料库"]').click(); await page.locator("#mat-f-name").fill("胡桃木"); },
    kept: async (page) => assert.equal(await page.locator("#mat-f-name").inputValue(), "胡桃木"),
  },
  {
    name: "auth", path: "/", kinds: ["local"], box: ".auth-box-2", close: ".mat-modal-close", after: "keep",
    open: async (page) => { await page.locator("#nav-auth").click(); await page.locator("#auth-code-input").fill("1234"); },
    kept: async (page) => assert.match(await page.locator("#auth-code-input").inputValue(), /1234/),
  },
  {
    name: "home-framing", path: "/", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await calculate(page);
      await page.locator("#wb-btn-framing").dispatchEvent("click");
    },
  },
  {
    name: "home-send", path: "/", box: '[data-testid="app-dialog"]', close: ".mat-modal-close", after: "abandon",
    open: async (page) => {
      await calculate(page);
      await page.locator("#wb-btn-send").dispatchEvent("click");
    },
  },
  {
    name: "close-window", path: "/", kinds: ["desktop"], box: ".close-confirm-box .mat-modal", close: ".mat-modal-close", after: "keep",
    open: (page) => page.evaluate(() => window.dispatchEvent(new Event("moss:close-requested"))),
  },
  {
    name: "key-drawer", path: "/", kinds: ["desktop"], box: ".ai-km-drawer", close: "header button, .ai-km-head button", after: "keep",
    open: async (page) => { await openSettings(page); await page.locator("#settings-open-key-manager-btn").click(); },
  },
  {
    name: "approval", path: "/", kinds: ["desktop"], approvals: () => [APPROVAL()], box: "#approval-card", close: ".mat-modal-close", after: "abandon",
    open: async (page) => { await page.locator('#approval-card input[type="checkbox"]').check(); },
  },
  {
    name: "ai-preview", path: "/", kinds: ["desktop"], recent: true, box: "#ai-preview-card", close: "#ai-preview-close", after: "abandon",
    open: async (page) => { await page.locator('#ai-preview-card input[type="checkbox"]').check(); },
  },
];

/** 可点的急停有几个、补位按钮是否正中可点、弹窗本体与关闭按钮是否压着急停、是否伸出屏幕。 */
const inspect = (page, box, close) => page.evaluate(({ box, close }) => {
  const reachable = (el) => {
    const r = el.getBoundingClientRect();
    const [x, y] = [r.x + r.width / 2, r.y + r.height / 2];
    return x > 0 && y > 0 && x < innerWidth && y < innerHeight && el.contains(document.elementFromPoint(x, y));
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
    overlap: overlaps(boxEl),
    closeOk: close ? [...boxEl.querySelectorAll(close)].some(reachable) : true,
    inside: b.left >= 0 && b.right <= innerWidth + 1 && b.top >= 0 && b.bottom <= innerHeight + 1,
    box: [b.left, b.top, b.right, b.bottom].map(Math.round),
  };
}, { box, close });

async function runCase(env, item, kind, vpName, viewport) {
  const label = `${item.name} @ ${vpName}`;
  let recent = null;
  const app = await openApp(env, { kind, viewport, approvals: item.approvals?.() || [], recent });
  const { page, st, context, open } = app;
  if (item.recent) st.recent = [st.workflow("wf-ai", { origin: "voice", created_at: now() + 5, updated_at: now() + 5 })];
  try {
    await open(item.path);
    await item.open(page);
    await page.locator(item.box).last().waitFor();
    await page.waitForFunction(() => document.querySelector("#app-dialog-estop"), null, { timeout: 5_000 });
    await page.waitForTimeout(250);
    const view = await inspect(page, item.box, item.close);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, `estop-${item.name}-${vpName}.png`) });
    assert.deepEqual(view.estops, ["app-dialog-estop"], `${label}：最上层有且只有一个能点的急停`);
    assert.equal(view.overlap, false, `${label}：弹窗不压急停 ${view.box}`);
    assert.ok(view.closeOk, `${label}：关闭按钮可点`);
    assert.ok(view.inside, `${label}：弹窗完整留在屏幕内 ${view.box}`);

    const before = st.posts.length;
    await page.locator("#app-dialog-estop").click();
    const result = dialog(page).filter({ hasText: /急停|停止/ });
    await result.waitFor({ timeout: 6_000 });
    const top = await result.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
    assert.ok(top, `${label}：急停结果在最上层看得见`);
    await page.waitForTimeout(300);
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

const env = await openAppEnv();
try {
  const only = process.env.CASE?.split(",");
  const jobs = [];
  for (const item of CASES) {
    if (only && !only.includes(item.name)) continue;
    const kinds = item.kinds || ["local", "desktop"];
    if (kinds.includes("local")) {
      for (const vp of ["small", "portrait", "landscape", "tablet"]) jobs.push([item, "local", vp, PHONES[vp]]);
    }
    if (kinds.includes("desktop")) {
      jobs.push([item, "desktop", "1440x900", { width: 1440, height: 900 }], [item, "desktop", "1280x760", { width: 1280, height: 760 }]);
    }
  }
  const failures = [];
  const worker = async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) {
      await runCase(env, ...job).catch((error) => failures.push(`${job[0].name} @ ${job[2]}: ${error.message.split("\n").slice(0, 6).join(" | ")}`));
    }
  };
  const total = jobs.length;
  await Promise.all(Array.from({ length: 3 }, worker));
  assert.deepEqual(failures, [], `${failures.length}/${total} 种弹窗场景未通过`);

  if (!only) {
    // 新写的遮罩没有登记过任何类名，也必须被补上急停；关掉后补位随之消失，不留第二个
    const { page, st, context, open } = await openApp(env, { viewport: PHONES.portrait });
    await open("/");
    assert.equal(await page.locator("#app-dialog-estop").count(), 0, "没有遮罩时不补第二个急停");
    await page.evaluate(() => {
      const mask = document.createElement("div");
      mask.id = "brand-new-overlay";
      mask.style.cssText = "position:fixed;inset:0;z-index:99999;background:#000";
      document.body.append(mask);
    });
    await page.locator("#app-dialog-estop").click();
    await page.waitForFunction(() => document.querySelector('[data-testid="app-dialog"]'));
    assert.ok(st.posts.some(isEstop), "未登记的新遮罩上急停照样发出");
    await page.evaluate(() => document.getElementById("brand-new-overlay").remove());
    await page.keyboard.press("Escape");
    await page.locator("#app-dialog-estop").waitFor({ state: "detached" });
    await context.close();

    // 已点确认、正在自动握手时按急停：握手成功后也不得接着发送
    let releaseProbe;
    const probe = new Promise((resolve) => { releaseProbe = resolve; });
    let holding = false;
    const late = await openApp(env, {
      kind: "desktop", viewport: { width: 1440, height: 900 }, connected: false,
      handler: async (p) => {
        if (p !== "/api/connection/check") return null;
        if (!holding) return { connected: false, summary: "未连接" };
        await probe;
        late.st.connected = true;
        return { connected: true, network_connected: true, summary: "控制器已连接", machine_limits: {}, features: {}, capabilities: {} };
      },
    });
    await late.open("/");
    await late.page.waitForTimeout(900);
    holding = true;
    await calculate(late.page);
    await late.page.locator("#wb-btn-send").dispatchEvent("click");
    await dialog(late.page).locator('[data-dialog-action="confirm"]').click();
    await late.page.waitForTimeout(200);
    assert.ok(late.st.posts.some((post) => post.path === "/api/connection/check"), "确认后正在自动握手");
    await late.page.locator("#nav-estop").click();
    releaseProbe();
    await late.page.waitForTimeout(700);
    assert.deepEqual(late.st.posts.filter(isMotion), [], "握手期间按过急停，不再继续发送");
    await late.context.close();
  }
  console.log(`DIALOG_ESTOP_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
