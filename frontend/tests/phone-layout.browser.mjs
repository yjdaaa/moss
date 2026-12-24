// 手机布局（2026-12-24，融合技术书 r135）：页面不横向溢出、底部导航、画板与任务浮层在手机上的位置、软键盘、AI 生图与发送进度浮层。
// Run: node tests/phone-layout.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { PHONES, openApp, openAppEnv } from "./_appFixture.mjs";

const shotDir = process.env.MOBILE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });
const shot = (page, name) => (shotDir ? page.screenshot({ path: path.join(shotDir, `v2-${name}.png`) }) : null);
const box = (page, selector) => page.locator(selector).first().boundingBox();
const hit = (page, selector) => page.locator(selector).first().evaluate((el) => {
  const r = el.getBoundingClientRect();
  return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
});
const JOB = {
  job_id: "job-1", workflow_id: "wf-9", state: "running", target: "192.0.2.10:23", mode: "network", phase: "sending",
  lines_sent: 37, total_lines: 100, elapsed_seconds: 62, remaining_seconds: 105, can_cancel: true,
};
const PAGES = [["/", "工作台"], ["/draw", "画板"], ["/material-lab", "材料"], ["/ai", "AI"], ["/camera", "摄像头"]];

const env = await openAppEnv();
const failures = [];
const scene = async (name, options, run) => {
  const app = await openApp(env, options);
  try {
    await run(app);
    assert.deepEqual(app.st.errors, [], "页面无异常");
  } catch (error) {
    failures.push(`${name}: ${error.message.split("\n").slice(0, 4).join(" | ")}`);
  } finally {
    await app.context.close();
  }
};

const layoutScene = (vp) => scene(`布局 ${vp}`, { kind: "remote", viewport: PHONES[vp] }, async ({ page, open }) => {
  const width = PHONES[vp].width;
  let anchors = null;
  for (const [url, short] of PAGES) {
    await open(url);
    await page.waitForTimeout(url === "/draw" ? 900 : 500);
    const label = `${vp} ${url}`;
    assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= width, `${label}：页面不比屏幕宽`);
    assert.equal(await page.evaluate(() => window.innerWidth), width, `${label}：内容没有把视口撑大`);
    assert.ok(await hit(page, "#nav-estop"), `${label}：急停可点`);
    // 设置、配对、急停各页都在同一位置
    const now = JSON.stringify([await box(page, "#nav-settings"), await box(page, "#nav-auth"), await box(page, "#nav-estop")]);
    anchors ??= now;
    assert.equal(now, anchors, `${label}：顶栏图标与急停不跳动`);
    // 底部导航：贴底一排、当前页高亮、最多 6 个
    const nav = await box(page, ".ob-phone-nav");
    assert.ok(Math.abs(nav.y + nav.height - PHONES[vp].height) <= 1 && nav.width === width, `${label}：导航贴底`);
    assert.equal((await page.locator('.ob-phone-nav [aria-current="page"]').innerText()).trim(), short);
    assert.ok((await page.locator(".ob-phone-nav button").count()) <= 6);
  }
  // 页面末尾内容不被导航盖住；切页回到顶部
  await page.locator(".ob-phone-nav button", { hasText: "材料" }).click();
  await page.locator(".material-lab-page").waitFor();
  await page.waitForTimeout(300);
  await page.evaluate(() => { document.scrollingElement.scrollTop = 1e6; });
  await page.waitForTimeout(150);
  const wizard = await box(page, "#lab-wizard");
  assert.ok(wizard.y + wizard.height <= (await box(page, ".ob-phone-nav")).y, `${vp}：最后一张卡片能完整滚出导航`);
  await page.locator(".ob-phone-nav button", { hasText: "工作台" }).click();
  await page.locator("#wb-link-summary").waitFor();
  assert.equal(await page.evaluate(() => document.scrollingElement.scrollTop), 0, `${vp}：切页回到顶部`);
});

const drawScene = (vp) => scene(`画板 ${vp}`, { viewport: PHONES[vp] }, async ({ page, open }) => {
  await open("/draw");
  await page.waitForTimeout(900);
  const { width } = PHONES[vp];
  // 每个绘图工具都在屏内且点得到
  const tools = await page.evaluate(() => [...document.querySelectorAll(".App-toolbar .ToolIcon.Shape")].map((el) => {
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.right <= innerWidth && el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }));
  assert.ok(tools.length >= 9 && tools.every(Boolean), `${vp}：绘图工具全部可点 ${tools}`);
  assert.ok(await hit(page, "#draw-ai-generate-btn"), `${vp}：AI 生图可点`);
  assert.match(await page.locator("#draw-status-bar").innerText(), /双指/);
  // 双指平移画布确实有效
  const cdp = await page.context().newCDPSession(page);
  const y = Math.round(PHONES[vp].height * 0.5);
  const sample = () => page.locator(".excalidraw canvas.static").screenshot();
  const beforePan = await sample();
  const touch = (type, dx) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: dx == null ? [] : [{ x: 120 + dx, y, id: 0 }, { x: 200 + dx, y, id: 1 }] });
  await touch("touchStart", 0);
  for (let i = 1; i <= 8; i += 1) await touch("touchMove", i * 8);
  await touch("touchEnd");
  await page.waitForTimeout(250);
  assert.notDeepEqual(await sample(), beforePan, `${vp}：双指拖动移动了画布`);

  // 生成预览与确认发送同一行；底部入口打开同一个抽屉的两页
  const [gen, send] = [await box(page, "#draw-dock-preview-btn"), await box(page, "#draw-dock-send-btn")];
  assert.ok(Math.abs(gen.y - send.y) <= 1, `${vp}：生成预览与确认发送同一行`);
  assert.ok(gen.height >= 44 && send.height >= 44, `${vp}：主要按钮够高`);
  for (const [entry, tab] of [["#draw-entry-craft", "#draw-drawer-tab-craft"], ["#draw-entry-send", "#draw-drawer-tab-send"]]) {
    assert.ok(await hit(page, entry), `${vp}：${entry} 可点`);
    await page.locator(entry).click();
    await page.locator(".draw-drawer.is-open").waitFor();
    assert.equal(await page.locator(tab).getAttribute("aria-selected"), "true");
    await page.waitForTimeout(300);
    if (entry.endsWith("send") && width <= 760) {
      await page.locator("#draw-send-connection").click();
      await page.locator("#device-connection-modal").waitFor();
      await page.locator("#device-conn-close").click();
    }
    await page.locator("#draw-drawer-close").click();
    await page.waitForTimeout(300);
  }
  // 选了绘图工具后，入口与 Excalidraw 的编辑按钮互不遮挡
  await page.locator('[data-testid="toolbar-rectangle"]').first().evaluate((el) => el.click());
  await page.waitForTimeout(200);
  for (const id of ["#draw-entry-craft", "#draw-entry-send"]) assert.ok(await hit(page, id), `${vp}：绘图时 ${id} 可点`);
  if (width <= 760) assert.ok(await hit(page, ".App-toolbar-content > .ToolIcon_type_button--show"), `${vp}：样式按钮可点`);
  // 保活页面切走再回来，视图不重置
  await page.locator(".ob-phone-nav button", { hasText: "工作台" }).click();
  await page.locator(".ob-phone-nav button", { hasText: "画板" }).click();
  await page.waitForTimeout(300);
  assert.match(await page.locator("#draw-status-bar").innerText(), /矩形/, `${vp}：切页回来工具还在`);

  // Excalidraw 自带弹窗也补急停，且关闭按钮不被压
  await page.locator(".main-menu-trigger").first().click();
  await page.getByText("帮助", { exact: true }).last().click();
  await page.locator(".excalidraw .Modal__content").waitFor();
  await page.locator("#app-dialog-estop").waitFor();
  await page.waitForTimeout(150);
  await shot(page, `draw-help-${vp}`);
  assert.ok(await hit(page, "#app-dialog-estop"), `${vp}：画板自带弹窗上急停可点`);
  // 铺满全屏时靠关闭按钮，没铺满时点空白处关闭
  if (vp !== "tablet") assert.ok(await hit(page, ".excalidraw .Dialog__close"), `${vp}：画板自带弹窗可关`);
});

const aiScene = () => scene("AI 生图", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/draw");
  await page.waitForTimeout(700);
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-generate").waitFor();
  await page.waitForTimeout(200);
  const cards = await page.locator(".draw-ai-preset").evaluateAll((els) => els.map((el) => Math.round(el.getBoundingClientRect().left)));
  assert.equal(new Set(cards).size, 2, "风格卡两列");
  assert.ok(await hit(page, "#draw-ai-generate"), "生成按钮一打开就可点");
  await page.locator("#draw-ai-modal").evaluate((el) => { el.scrollTop = el.scrollHeight; });
  await page.waitForTimeout(100);
  assert.ok(await hit(page, "#draw-ai-generate"), "滚到底仍可点");
});

const keyboardScene = () => scene("软键盘", { viewport: PHONES.portrait }, async ({ page, open }) => {
  await open("/");
  const field = page.locator(".home-page textarea").first();
  await field.click();
  assert.ok(await page.locator(".ob-phone-nav").isVisible(), "没有键盘时导航还在");
  await page.setViewportSize({ width: 390, height: 500 });
  await page.locator(".ob-phone-nav").waitFor({ state: "hidden" });
  await page.setViewportSize(PHONES.portrait);
  await page.locator(".ob-phone-nav").waitFor({ state: "visible" });
});

const homeScene = () => scene("工作台", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/");
  assert.equal(await page.locator("#wb-layout-lock:visible").count(), 0, "竖屏没有布局锁");
  assert.equal(await page.locator(".job-dispatch-card").evaluate((el) => getComputedStyle(el).position), "static", "操作卡不吸底");
  const recent = await page.locator("#wb-recent-tasks > summary").evaluate((el) => el.getBoundingClientRect().height);
  assert.ok(recent < 48, `最近任务一行（${recent}）`);
  await page.locator('details[id$="head-jog"] > summary').click();
  const sizes = await page.locator(".wb-jog-body .wb-jog-btn").evaluateAll((els) => els.map((el) => el.getBoundingClientRect()).map((r) => [Math.round(r.width), Math.round(r.height)]));
  assert.ok(sizes.length >= 5 && sizes.every(([w, h]) => w >= 44 && h >= 44), `移头按钮够大 ${JSON.stringify(sizes)}`);
  await page.locator(".wb-jog-body").scrollIntoViewIfNeeded();
  await shot(page, "home-jog-small");
});

const labScene = () => scene("材料实验室", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/material-lab");
  await page.locator(".ob-mtbl tbody tr").first().waitFor();
  assert.equal(await page.locator("#lab-wizard").getAttribute("data-open"), "false", "向导默认收起");
  const tops = await page.evaluate(() => [".ob-mtbl", "#lab-wizard"].map((s) => document.querySelector(s).getBoundingClientRect().top));
  assert.ok(tops[0] < tops[1], "先选材料，向导在后");
  assert.equal(await page.locator(".lab-more").isVisible(), false);
  await page.locator(".lab-more-toggle").click();
  assert.ok(await page.getByRole("button", { name: "导出库" }).isVisible(), "导出在更多里");
  await page.locator("#lab-wizard-toggle").click();
  await page.locator("#lab-wizard-steps").waitFor();
  assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= 360, "向导展开不溢出");
  await page.locator("#lab-wizard").scrollIntoViewIfNeeded();
  await shot(page, "lab-wizard-small");
});

const jobScene = (vp) => scene(`任务浮层 ${vp}`, { viewport: PHONES[vp], jobs: [JOB] }, async ({ page, st, open }) => {
  for (const url of ["/", "/draw"]) {
    await open(url);
    const dock = page.locator(vp === "landscape" ? "#job-progress-pill" : "#job-progress-dock");
    await dock.waitFor();
    await page.waitForTimeout(700);
    const r = await dock.boundingBox();
    const nav = await box(page, ".ob-phone-nav");
    assert.ok(r.y + r.height <= nav.y, `${vp} ${url}：浮层不压导航`);
    await shot(page, `job-${vp}${url === "/" ? "-home" : "-draw"}`);
    if (url === "/draw" && vp === "landscape") {
      const send = await box(page, "#draw-dock-send-btn");
      assert.ok(r.y + r.height <= send.y || r.x >= send.x + send.width, "胶囊不压画板底栏");
    }
  }
  if (vp === "landscape") {
    assert.ok(await hit(page, "#job-progress-pill-estop"), "胶囊上能急停");
    await page.locator("#job-progress-pill-cancel").click();
    await page.locator('[data-dialog-action="confirm"]').click();
    await page.waitForTimeout(200);
    assert.ok(st.posts.some((post) => post.body.action === "cancel"), "胶囊上能取消");
    await page.locator("#job-progress-pill-open").click();
    await page.locator("#job-progress-dock").waitFor();
  }
});

const sendOverlayScene = (vp) => scene(`发送进度 ${vp}`, {
  kind: "desktop", viewport: PHONES[vp], touch: true,
  approvals: [{ approval_id: "ap-1", status: "pending", created_at: Math.floor(Date.now() / 1000), kind: "workflow_confirm_send", target_record: "wf-ap", source: "gateway", digest: "d".repeat(64), summary: "开始加工", expires_at: Math.floor(Date.now() / 1000) + 120, target: {} }],
  handler: (p, body, st) => {
    if (/\/approve$/.test(p)) { st.approvals = []; return { result: { workflow_id: "wf-ap", status: "sending", send_result: { target: "192.0.2.10:23" } } }; }
    if (p === "/api/workflow" && body.workflow_id === "wf-ap" && !st.approvals.length) return st.workflow("wf-ap", { status: "sending", send_result: { running: true, lines_sent: 1, total_lines: 10, target: "192.0.2.10:23" } });
    return null;
  },
}, async ({ page, st, open }) => {
  await open("/");
  await page.locator("#approval-site-check").check();
  await page.locator("#approval-approve").click();
  await page.locator("#send-overlay").waitFor();
  await page.waitForTimeout(400);
  const reachable = await page.evaluate(() => ["nav-estop", "app-dialog-estop", "send-estop"].filter((id) => {
    const el = document.getElementById(id);
    const r = el?.getBoundingClientRect();
    return r && el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }));
  await shot(page, `send-overlay-${vp}`);
  assert.equal(reachable.length, 1, `发送进度浮层上只有一个急停 ${reachable}`);
  await page.locator(`#${reachable[0]}`).click();
  await page.locator('[data-testid="app-dialog"]').filter({ hasText: /急停/ }).waitFor();
  assert.ok(st.posts.some((post) => post.path === "/api/safe-action" && post.body.action === "emergency_stop"));
});

const desktopScene = () => scene("电脑布局不变", { kind: "desktop", viewport: { width: 1440, height: 900 } }, async ({ page, open }) => {
  await open("/material-lab");
  await page.locator(".ob-mtbl").waitFor();
  assert.equal(await page.locator(".ob-phone-nav, .ob-top-phone-actions").count(), 0);
  assert.ok(await page.getByRole("button", { name: "导出库" }).isVisible());
  assert.equal(await page.locator(".lab-more-toggle").isVisible(), false);
  await open("/draw");
  await page.locator("#draw-tab-craft-btn").waitFor();
  assert.equal(await page.locator(".draw-drawer-entries").isVisible(), false);
});

try {
  const jobs = [
    ...["small", "portrait", "landscape", "tablet"].flatMap((vp) => [() => layoutScene(vp), () => drawScene(vp)]),
    aiScene, keyboardScene, homeScene, labScene, desktopScene,
    ...["portrait", "landscape"].flatMap((vp) => [() => jobScene(vp), () => sendOverlayScene(vp)]),
  ];
  const total = jobs.length;
  await Promise.all(Array.from({ length: 3 }, async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) await job();
  }));
  assert.deepEqual(failures, [], `${failures.length}/${total} 个场景未通过`);
  console.log(`PHONE_LAYOUT_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
