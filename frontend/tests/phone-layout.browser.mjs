// 手机布局（2026-12-24，融合技术书 r135）：页面不横向溢出、底部导航、画板与任务浮层在手机上的位置、软键盘、AI 生图与发送进度浮层。
// Run: node tests/phone-layout.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { PHONES, openApp, openAppEnv } from "./_appFixture.mjs";
import { waitUntil } from "./_harness.mjs";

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
const PAGES = [["/", "首页"], ["/draw", "画板"], ["/material-lab", "材料"], ["/device", "设备"], ["/settings", "设置"]];
const TABBAR = '[data-testid="phone-tabbar"]';

const env = await openAppEnv();
const failures = [];
const scene = async (name, options, run) => {
  const app = await openApp(env, options);
  try {
    app.page.setDefaultTimeout(process.env.CI || process.env.GITHUB_ACTIONS || process.env.MOSS_VERIFY_BROWSER ? 15_000 : 6000);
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
    // 急停各页都在同一位置且不跳动
    const now = JSON.stringify(await box(page, "#nav-estop"));
    anchors ??= now;
    assert.equal(now, anchors, `${label}：顶栏急停不跳动`);
    // 底部导航：贴底一排、当前页高亮、正好 5 个
    const nav = await box(page, TABBAR);
    assert.ok(Math.abs(nav.y + nav.height - PHONES[vp].height) <= 2 && Math.abs(nav.width - width) <= 1, `${label}：导航贴底 ${JSON.stringify(nav)}`);
    assert.equal((await page.locator(`${TABBAR} [aria-current="page"]`).innerText()).trim(), short);
    assert.equal(await page.locator(`${TABBAR} button`).count(), 5);
  }
  // 页面末尾内容不被导航盖住；切页回到顶部
  await page.locator(`${TABBAR} button`, { hasText: "材料" }).click();
  await page.locator('[data-testid="materials-page"]').waitFor();
  await page.waitForTimeout(300);
  await page.evaluate(() => {
    const main = document.querySelector(".m-main");
    if (main) main.scrollTop = 1e6;
    else document.scrollingElement.scrollTop = 1e6;
  });
  await page.waitForTimeout(150);
  const lastBtn = await box(page, '[data-testid="materials-fine-cal-btn"]');
  assert.ok(lastBtn.y + lastBtn.height <= (await box(page, TABBAR)).y + 1, `${vp}：材料页末行能完整滚出导航`);
  await page.locator(`${TABBAR} button`, { hasText: "首页" }).click();
  await page.locator('[data-page="home"]').waitFor();
  assert.equal(await page.evaluate(() => document.querySelector(".m-main")?.scrollTop ?? document.scrollingElement.scrollTop), 0, `${vp}：切页回到顶部`);
});

// 假场景的单个实心矩形与材料板同心。回到内容后，上下工具栏预留不同，
// 画面中心可能落在图形外。等板子回到画面且触点未被遮挡，再真实点选一次。
async function tapRestoredShape(page) {
  const point = await page.waitForFunction(() => {
    const board = document.querySelector('[data-testid="draw-board"][data-ready="true"]')?.getBoundingClientRect();
    const stage = document.querySelector('[data-testid="draw-stage"]')?.getBoundingClientRect();
    if (!board?.width || !board.height || !stage) return false;
    if (board.left < stage.left - 2 || board.right > stage.right + 2 ||
        board.top < stage.top - 2 || board.bottom > stage.bottom + 2) return false;
    const x = board.left + board.width / 2;
    const y = board.top + board.height / 2;
    return document.elementFromPoint(x, y)?.matches(".excalidraw canvas.interactive") && { x, y };
  });
  const { x, y } = await point.jsonValue();
  await point.dispose();
  await page.touchscreen.tap(x, y);
  await page.locator("#draw-ai-bar").waitFor();
}

const drawScene = (vp) => scene(`画板 ${vp}`, { viewport: PHONES[vp] }, async ({ page, open }) => {
  await open("/draw");
  await page.waitForTimeout(900);
  const { width } = PHONES[vp];
  // 每个绘图工具都在屏内且点得到
  const tools = await page.evaluate(() => [...document.querySelectorAll("[aria-label=画板工具] button")].map((el) => {
    const r = el.getBoundingClientRect();
    return r.width >= 44 && r.height >= 44 && r.left >= 0 && r.right <= innerWidth && el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  }));
  assert.ok(tools.length === 8 && tools.every(Boolean), `${vp}：绘图工具全部可点 ${tools}`);
  await page.click("#draw-tool-shape");
  const shapes = page.locator('#draw-panel [id^="draw-tool-"]');
  assert.equal(await shapes.count(), 7);
  for (const choice of await shapes.all()) await choice.click({ trial: true });
  await page.click("#draw-panel-close");
  assert.ok(await hit(page, "#draw-ai-generate-btn"), `${vp}：AI 生图可点`);
  assert.match(await page.locator("#draw-status-bar").innerText(), /双指/);
  // 双指平移画布确实有效
  const cdp = await page.context().newCDPSession(page);
  const surface = await box(page, "[data-testid=draw-stage]");
  if (surface.height < 300) {
    await page.click("#draw-more");
    await page.getByText("让图案回到画面中间").click();
  }
  const sample = async () => Buffer.from(await page.locator(".excalidraw canvas.static").evaluate((el) => el.toDataURL()));
  // 机器忙时画布要多等一会才画完：等到连续两张一样为止，一直在变就算失败
  let beforePan = await sample();
  let settled = false;
  for (let i = 0; i < 12 && !settled; i += 1) {
    await page.waitForTimeout(300);
    const next = await sample();
    settled = next.equals(beforePan);
    beforePan = next;
  }
  assert.ok(settled, `${vp}：不操作时画布不变`);
  // 材料板的标签条盖在画布上，按到它拖的是板子：从画面中间往外找两指都落在画布上的高度
  const y = await page.evaluate(({ top, height }) => {
    const onCanvas = (x, py) => document.elementFromPoint(x, py)?.matches(".excalidraw canvas.interactive");
    const middle = Math.round(top + height / 2);
    for (let off = 0; off < height / 2; off += 4) {
      const found = [middle + off, middle - off].find((py) => onCanvas(120, py) && onCanvas(200, py));
      if (found) return found;
    }
    return null;
  }, { top: surface.y, height: surface.height });
  assert.ok(y, `${vp}：画布上找得到放两根手指的位置`);
  const touch = (type, dx) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: dx == null ? [] : [{ x: 120 + dx, y, id: 0 }, { x: 200 + dx, y, id: 1 }] });
  await touch("touchStart", 0);
  for (let i = 1; i <= 8; i += 1) await touch("touchMove", i * 8);
  await touch("touchEnd");
  await waitUntil(async () => !(await sample()).equals(beforePan), `${vp}：双指拖动移动了画布`);

  // 走边框与开始雕刻同一行；底部入口打开对应面板
  const [gen, send] = [await box(page, "#draw-frame"), await box(page, "#draw-dock-send-btn")];
  assert.ok(Math.abs(gen.y - send.y) <= 1, `${vp}：走边框与开始雕刻同一行`);
  assert.ok(gen.height >= 44 && send.height >= 44, `${vp}：主要按钮够高`);
  for (const [entry, tab] of [["#draw-tab-craft-btn", "craft"], ["#draw-dock-preview-summary", "send"]]) {
    assert.ok(await hit(page, entry), `${vp}：${entry} 可点`);
    await page.locator(entry).click();
    await page.locator("#draw-panel").waitFor();
    assert.equal(await page.locator("#draw-panel").getAttribute("data-panel"), tab);
    await page.waitForTimeout(300);
    await page.locator("#draw-panel-close").click();
    await page.waitForTimeout(300);
  }
  if (width <= 760) {
    await page.click("#draw-more");
    await page.locator("#draw-dock-connection").click();
    await page.locator("#device-connection-modal").waitFor();
    await page.locator("#device-conn-close").click();
  }
  // 选了绘图工具后，入口与 Excalidraw 的编辑按钮互不遮挡
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-rectangle");
  await page.waitForTimeout(200);
  for (const id of ["#draw-tab-craft-btn", "#draw-dock-preview-summary"]) assert.ok(await hit(page, id), `${vp}：绘图时 ${id} 可点`);
  if (width <= 760) assert.ok(await hit(page, "#draw-more"), `${vp}：样式按钮可点`);
  // 图形移出屏幕后「滚动回到内容」不压任何操作；点回来再选中图形，入口仍可点
  if (vp !== "tablet") {
    const backTo = page.locator("#draw-return");
    for (let round = 0; round < 3; round += 1) {
      await touch("touchStart", 0);
      for (let i = 1; i <= 10; i += 1) await touch("touchMove", i * 50);
      await touch("touchEnd");
      // 小屏第一次平移就可能露出居中按钮，继续在原处起手会点中它。
      if (await backTo.isVisible()) break;
    }
    await backTo.waitFor();
    assert.ok(await hit(page, "#draw-return"), `${vp}：回到内容可点`);
    const r = await backTo.boundingBox();
    for (const id of ["#draw-frame", "#draw-tab-craft-btn", "#draw-ai-generate-btn", "#draw-status-bar"]) {
      const o = await box(page, id);
      assert.ok(r.y >= o.y + o.height || r.y + r.height <= o.y || r.x >= o.x + o.width || r.x + r.width <= o.x, `${vp}：回到内容不压 ${id}`);
    }
    await page.click("#draw-tool-selection");
    await backTo.click();
    await backTo.waitFor({ state: "detached" });
    await tapRestoredShape(page);
    await page.waitForTimeout(500);
    await shot(page, `draw-tapped-${vp}`);
    for (const id of ["#draw-tab-craft-btn", "#draw-dock-preview-summary"]) assert.ok(await hit(page, id), `${vp}：选中图形时 ${id} 可点`);
    await page.click("#draw-tool-shape");
    await page.click("#draw-tool-rectangle");
  }
  // 保活页面切走再回来，视图不重置
  await page.locator(`${TABBAR} button`, { hasText: "首页" }).click();
  await page.locator(`${TABBAR} button`, { hasText: "画板" }).click();
  await page.waitForTimeout(300);
  assert.match(await page.locator("#draw-status-bar").innerText(), /矩形/, `${vp}：切页回来工具还在`);

  // Excalidraw 自带弹窗也补急停，且关闭按钮不被压
  await page.locator("#draw-more").first().click();
  await page.getByText("快捷键和帮助", { exact: true }).last().click();
  await page.locator(".excalidraw .Modal__content").waitFor();
  const helpEstop = page.locator("#nav-estop, #app-dialog-estop").last();
  await helpEstop.waitFor();
  await page.waitForTimeout(150);
  await shot(page, `draw-help-${vp}`);
  assert.ok(await hit(page, "#" + await helpEstop.getAttribute("id")), `${vp}：画板自带弹窗上急停可点`);
  // 铺满全屏时靠关闭按钮，没铺满时点空白处关闭
  if (vp !== "tablet") assert.ok(await hit(page, ".excalidraw .Dialog__close"), `${vp}：画板自带弹窗可关`);
});

const aiScene = () => scene("AI 生图", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/draw");
  await page.waitForTimeout(700);
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-generate").waitFor();
  await page.waitForTimeout(200);
  const cards = await page.locator("[data-draw-ai-preset]").evaluateAll((els) => els.map((el) => Math.round(el.getBoundingClientRect().left)));
  assert.equal(new Set(cards).size, 2, "风格卡两列");
  assert.ok(await hit(page, "#draw-ai-generate"), "生成按钮一打开就可点");
  await page.locator("#draw-ai-modal .m-sheet-body").evaluate((el) => { el.scrollTop = el.scrollHeight; });
  await page.waitForTimeout(100);
  assert.ok(await hit(page, "#draw-ai-generate"), "滚到底仍可点");
});

const keyboardScene = () => scene("软键盘", { viewport: PHONES.portrait }, async ({ page, open }) => {
  await open("/material-lab");
  const field = page.getByTestId("materials-search-input");
  await field.click();
  assert.ok(await page.locator(TABBAR).isVisible(), "没有键盘时导航还在");
  await page.setViewportSize({ width: 390, height: 500 });
  await page.locator(TABBAR).waitFor({ state: "hidden" });
  await page.setViewportSize(PHONES.portrait);
  await page.locator(TABBAR).waitFor({ state: "visible" });

  await open("/?p=workbench&tool=text");
  const text = page.getByTestId("make-text-input");
  await text.focus();
  await page.setViewportSize({ width: 390, height: 500 });
  await page.waitForFunction(() => document.documentElement.classList.contains("is-keyboard-open"));
  assert.equal(await text.evaluate(el => el === document.activeElement), true);
  await page.locator("#nav-estop").click({ trial: true });
});

const homeScene = () => scene("新首页、创作弹层与移头", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/");
  await page.locator('[data-testid="home-make-text"]').click();
  await page.locator('[data-testid="make-sheet"]').waitFor();
  await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= 360, "360 宽下创作弹层不溢出");
  const primaryBox = await box(page, '[data-testid="make-primary-btn"]');
  assert.ok(primaryBox.height >= 44 && primaryBox.x + primaryBox.width <= 360, `创作主按钮完整可点 ${JSON.stringify(primaryBox)}`);
  await page.keyboard.press("Escape");
  await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });

  await open("/device/laser");
  const jog = page.locator("#laser-open-jog");
  assert.equal(await page.locator("#wb-layout-lock:visible").count(), 0, "竖屏没有布局锁");
  assert.ok(!["fixed", "sticky"].includes(await jog.evaluate((el) => getComputedStyle(el).position)), "移动入口不吸底");
  await jog.click();
  const sizes = await page.locator('#laser-jog button[id^="laser-jog-"]').evaluateAll((els) => els.map((el) => el.getBoundingClientRect()).map((r) => [Math.round(r.width), Math.round(r.height)]));
  assert.ok(sizes.length >= 8 && sizes.every(([w, h]) => w >= 44 && h >= 44), `移头按钮够大 ${JSON.stringify(sizes)}`);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "移头弹层无横向溢出");
  await shot(page, "home-jog-small");
});

const labScene = () => scene("新材料页与 360 宽试刻停止按钮", { viewport: PHONES.small }, async ({ page, open }) => {
  await open("/material-lab");
  await page.locator('[data-testid="material-item"][data-material-name="椴木"]').waitFor();
  assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= 360, "材料列表 360 宽不溢出");
  await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
  await page.locator('[data-testid="material-detail-page"]').waitFor();
  assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= 360, "材料详情 360 宽不溢出");
  await page.locator('[data-testid="material-detail-test-btn"]').click();
  await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"]').waitFor();
  await page.locator('[data-testid="test-burn-start-btn"]').click();
  const dlg = page.locator('[data-testid="app-dialog"]');
  await dlg.waitFor();
  await dlg.locator('[data-dialog-action="confirm"]').click();
  await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();
  const stopBox = await box(page, '[data-testid="test-burn-stop-btn"]');
  const minBox = await box(page, '[data-testid="test-burn-minimize-btn"]');
  assert.ok(minBox.x >= 0 && minBox.x + minBox.width <= 360 && minBox.height >= 44, `360 宽收起按钮完整可点 ${JSON.stringify(minBox)}`);
  assert.ok(stopBox.x >= 0 && stopBox.x + stopBox.width <= 360 && stopBox.height >= 44, `360 宽停止按钮不得被裁切 ${JSON.stringify(stopBox)}`);
  assert.ok(await hit(page, '[data-testid="test-burn-stop-btn"]'), "360 宽停止按钮中心直接可点");
  await shot(page, "lab-test-run-small");
});

const jobScene = (vp) => scene(`任务浮层 ${vp}`, { viewport: PHONES[vp], jobs: [JOB] }, async ({ page, st, open }) => {
  for (const url of ["/", "/draw"]) {
    await open(url);
    if (vp === "portrait") {
      if (url === "/draw") await page.locator("#nav-hardware-status").filter({ hasText: "正在雕刻" }).click();
      await page.locator("#job-progress-dock").waitFor();
      assert.ok(await hit(page, "#nav-estop"), "弹层中急停可点");
      await page.locator("#job-progress-minimize").click();
    }
    const dock = page.locator("#nav-hardware-status");
    await dock.waitFor();
    await page.waitForTimeout(700);
    const r = await dock.boundingBox();
    const nav = await box(page, TABBAR);
    assert.ok(r.y + r.height <= nav.y + 1, `${vp} ${url}：浮层不压导航`);
    await shot(page, `job-${vp}${url === "/" ? "-home" : "-draw"}`);
    if (url === "/draw" && vp !== "portrait") {
      const send = await box(page, "#draw-dock-send-btn");
      assert.ok(r.y + r.height <= send.y || r.x >= send.x + send.width, "胶囊不压画板底栏");
    }
  }
  if (vp !== "portrait") {
    assert.ok(await hit(page, "#job-progress-pill-estop"), "胶囊上能急停");
    await page.locator("#job-progress-pill-cancel").click();
    await page.locator('[data-dialog-action="confirm"]').click();
    const cancelSent = () => st.posts.some((post) => post.body.action === "cancel");
    await waitUntil(cancelSent, "胶囊上能取消");
    await page.locator("#nav-hardware-status").click();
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
  const siteCheck = page.locator("#approval-site-check");
  await siteCheck.waitFor({ state: "visible" });
  const checkBoxRect = await siteCheck.locator("xpath=ancestor::label[1]").boundingBox();
  assert.ok(
    checkBoxRect && checkBoxRect.y >= 0 && checkBoxRect.y + checkBoxRect.height <= PHONES[vp].height,
    `${vp} 审批卡必选安全勾选框须首眼完整可见`,
  );
  await siteCheck.check();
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
  assert.equal(st.posts.filter((post) => post.path === "/api/safe-action" && post.body.action === "emergency_stop").length, 1);
});

/** 横屏手机跨过 900px 断点后不得混进电脑排版。 */
const landscapeScene = (vp) => scene(`横屏 ${vp}`, { viewport: PHONES[vp] }, async ({ page, open }) => {
  await open("/");
  await page.locator('[data-testid="home-make-grid"]').waitFor();
  await page.waitForTimeout(300);
  assert.equal(await page.locator("nav.m-ftabs").count(), 0, "横屏手机不得出现电脑端中间页签");
  assert.ok(await page.locator(TABBAR).isVisible(), "横屏手机仍用底部导航");
  assert.ok(await hit(page, "#nav-estop"), `${vp}：横屏首页急停可点`);
  await shot(page, `home-${vp}`);
  await open("/draw");
  await page.waitForTimeout(800);
  assert.equal(await page.locator(".draw-top-right-tabs:visible").count(), 0, "没有右上抽屉标签");
  const [bar, gen, craft] = [await box(page, "[data-testid=draw-bottom]"), await box(page, "#draw-frame"), await box(page, "#draw-tab-craft-btn")];
  for (const item of [gen, craft]) assert.ok(item.y >= bar.y - 1 && item.y + item.height <= bar.y + bar.height + 1, "入口与生成按钮并进菜单栏");
  await shot(page, `draw-${vp}`);
  // 选中图形：微调条浮在菜单栏上方，不压菜单栏里的按钮
  await page.click("#draw-more");
  await page.getByText("让图案回到画面中间").click();
  await tapRestoredShape(page);
  await page.waitForTimeout(200);
  assert.doesNotMatch(await page.locator("#draw-status-bar").innerText(), /加粗/, "点选图形的同一次点击不误触微调条");
  const sel = await box(page, "#draw-ai-bar");
  assert.ok(sel.y + sel.height <= bar.y + 2 && sel.x >= 0 && sel.x + sel.width <= PHONES[vp].width, `微调条完整露出 ${JSON.stringify(sel)}`);
  for (const id of ["#draw-tab-craft-btn", "#draw-dock-preview-summary", "#draw-more"]) assert.ok(await hit(page, id), `选中时 ${id} 可点`);
  await shot(page, `draw-selected-${vp}`);
});

/** 横放平板打字时键盘把页面压矮，不能因此跳成手机布局。 */
const tabletKeyboardScene = () => scene("平板键盘", { viewport: { width: 1180, height: 820 } }, async ({ page, open }) => {
  await open("/material-lab");
  assert.equal(await page.locator(TABBAR).count(), 0, "横放平板用电脑布局");
  await page.getByTestId("materials-search-input").click();
  await page.setViewportSize({ width: 1180, height: 420 });
  await page.waitForTimeout(200);
  assert.equal(await page.locator(TABBAR).count(), 0, "弹出键盘仍是电脑布局");
});

/** 安卓返回键：外壳调用 __mossHandleBack，返回 false 时退到后台。 */
const backScene = () => scene("返回键", { viewport: PHONES.portrait }, async ({ page, st, open }) => {
  const back = async () => {
    const handled = await page.evaluate(() => window.__mossHandleBack());
    await page.waitForTimeout(250);
    return handled;
  };
  const pathname = () => new URL(page.url()).pathname;
  await open("/");
  await page.waitForTimeout(300);
  assert.equal(await back(), false, "首页没有东西开着：交给外壳退到后台");

  // 叠加的弹窗一次只关最上层
  await page.locator("#nav-hardware-status").click();
  await page.locator("#device-connection-modal").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator("#device-connection-modal").count(), 0, "设备连接弹窗关掉");

  // 待确认的发送按取消处理（新版创作弹层 → 开刻确认框 → 返回先关确认框、再关弹层回首页）
  await page.getByText(/雕刻机已连接|正在雕刻/).first().waitFor({ timeout: 8_000 });
  await page.locator('[data-testid="home-make-text"]').click();
  await page.locator('[data-testid="make-sheet"]').waitFor();
  await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
  await page.locator('[data-testid="make-primary-btn"]:enabled').filter({ hasText: "开始雕刻" }).click();
  await page.locator('[data-testid="app-dialog"]').waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 0);
  assert.equal(st.posts.some((post) => post.body.action === "confirm_send"), false, "返回键不会确认发送");
  assert.equal(await back(), true, "再按返回关掉创作弹层");
  assert.equal(await page.locator('[data-testid="make-sheet"]').count(), 0);
  assert.equal(pathname(), "/");

  await page.locator(`${TABBAR} button`, { hasText: "画板" }).click();
  await page.locator("#draw-dock-preview-summary").waitFor();
  await page.waitForTimeout(700);
  await page.locator("#draw-dock-preview-summary").click();
  await page.locator("#draw-panel").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator("#draw-panel").count(), 0, "抽屉关掉");
  await page.locator("#draw-ai-generate-btn").click();
  await page.locator("#draw-ai-modal").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator("#draw-ai-modal").count(), 0, "AI 生图关掉");
  await page.locator("#draw-more").first().click();
  await page.locator("#draw-panel[data-panel=more]").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator("#draw-panel[data-panel=more]").count(), 0, "画板菜单关掉");
  await page.locator("#draw-more").first().click();
  await page.getByText("快捷键和帮助", { exact: true }).last().click();
  await page.locator(".excalidraw .Modal__content").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator(".excalidraw .Modal__content").count(), 0, "画板帮助关掉");
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-rectangle");
  await page.click("#draw-more");
  await page.click("#draw-style");
  await page.locator("#draw-panel[data-panel=style]").waitFor();
  assert.equal(await back(), true);
  assert.equal(await page.locator("#draw-panel[data-panel=style]").count(), 0, "样式面板关掉");
  assert.equal(pathname(), "/draw", "关弹窗不换页");

  await page.locator(`${TABBAR} button`, { hasText: "材料" }).click();
  await page.waitForTimeout(200);
  assert.equal(await back(), true);
  assert.equal(pathname(), "/draw", "回上一页");
  assert.equal(await back(), true);
  assert.equal(pathname(), "/", "再回首页");
  assert.equal(await back(), false);

  // 直接打开深层子页（刷新/无历史栈）：按层级先回父级 /settings，再回首页 /
  await open("/settings/advanced");
  await page.evaluate(() => history.replaceState({ obIndex: 0 }, ""));
  await page.reload();
  await page.locator("#nav-estop").waitFor();
  assert.equal(await back(), true);
  assert.equal(pathname(), "/settings", "深层页没有上一页历史时按层级先回上一层");
  await page.evaluate(() => history.replaceState({ obIndex: 0 }, ""));
  await page.reload();
  await page.locator("#nav-estop").waitFor();
  assert.equal(await back(), true);
  assert.equal(pathname(), "/", "顶层非首页没有上一页时回首页");
});

const desktopScene = () => scene("电脑布局不变", { kind: "desktop", viewport: { width: 1440, height: 900 } }, async ({ page, open }) => {
  await open("/material-lab");
  await page.locator('[data-testid="materials-page"]').waitFor();
  assert.equal(await page.locator(TABBAR).count(), 0);
  assert.ok(await page.locator('[data-testid="materials-io-btn"]').isVisible());
  assert.ok(await page.locator('[data-testid="materials-fine-cal-btn"]').isVisible());
  await open("/draw");
  await page.locator("#draw-tab-craft-btn").waitFor();
  assert.equal(await page.locator(".draw-drawer-entries").isVisible(), false);
});

try {
  const jobs = [
    ...["small", "portrait", "landscape", "wide", "widest", "tablet"].flatMap((vp) => [() => layoutScene(vp), () => drawScene(vp)]),
    ...["landscape", "wide", "widest"].map((vp) => () => landscapeScene(vp)),
    aiScene, keyboardScene, tabletKeyboardScene, backScene, homeScene, labScene, desktopScene,
    ...["portrait", "landscape", "wide"].flatMap((vp) => [() => jobScene(vp), () => sendOverlayScene(vp)]),
  ];
  const total = jobs.length;
  const workers = process.env.CI || process.env.GITHUB_ACTIONS ? 2 : 3;
  await Promise.all(Array.from({ length: workers }, async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) await job();
  }));
  assert.deepEqual(failures, [], `${failures.length}/${total} 个场景未通过`);
  console.log(`PHONE_LAYOUT_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
