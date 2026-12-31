// 状态胶囊原地长成“正在雕刻”面板浏览器验收测试（v6 第二段）：
// 覆盖 9 业务场景 × 电脑 1440/960、手机竖屏 390/360、手机横屏 844×390：
// - 展开起点与胶囊重合、终点对齐且不压急停（四角+中心全程可达）；
// - 展开后 50ms 内动画中直接点中“停下来”与“只急停这台”，各只发一次正确请求；
// - 展开/收起中途按顶栏急停，只发一次且立刻清影；
// - 半途收起、半途再点开位置与速度连续不跳；
// - “更多”展开高度自然变化、动画期单→双任务切换不卡半截；
// - 必须关气泵不可收起、走边框/断线/外部占用/报警/空跑/发送切面板、减少动态效果直达、窗口缩放跟随。
// Run: node tests/run-capsule.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openApp, openAppEnv, PHONES } from "./_appFixture.mjs";

const SHOT_DIR = process.env.MOSS_CAPSULE_SHOT_DIR || "";
if (SHOT_DIR) mkdirSync(SHOT_DIR, { recursive: true });

const JOB_A = {
  job_id: "job-cap-a",
  workflow_id: "wf-cap-a",
  mode: "network",
  target: "192.0.2.10:23",
  state: "running",
  phase: "streaming",
  lines_sent: 37,
  total_lines: 100,
  elapsed_ms: 62_000,
};
const JOB_B = {
  ...JOB_A,
  job_id: "job-cap-b",
  workflow_id: "wf-cap-b",
  target: "192.0.2.11:23",
  lines_sent: 18,
};

async function saveShot(page, name) {
  if (!SHOT_DIR) return;
  await page.screenshot({ path: path.join(SHOT_DIR, name) });
}

const wake = (page) => page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));

/** 检查顶栏 #nav-estop 中心与四角（内缩 6px）全部直接可点，且面板不压急停、不出视口。 */
async function assertEstopAndBounds(page, label, { allowOverlap = false } = {}) {
  const res = await page.evaluate(({ allowOvl }) => {
    const estop = document.getElementById("nav-estop");
    const dock = document.getElementById("job-progress-dock");
    if (!estop) return { ok: false, reason: "缺少 #nav-estop" };
    const er = estop.getBoundingClientRect();
    const INSET = 6;
    const pts = [
      [er.left + er.width / 2, er.top + er.height / 2],
      [er.left + INSET, er.top + INSET],
      [er.right - INSET, er.top + INSET],
      [er.left + INSET, er.bottom - INSET],
      [er.right - INSET, er.bottom - INSET],
    ];
    const hits = pts.map(([x, y]) => {
      const top = document.elementFromPoint(x, y);
      return Boolean(top && (estop.contains(top) || top.closest("#app-dialog-estop")));
    });
    const dr = dock?.getBoundingClientRect() || null;
    const overlap = Boolean(
      !allowOvl && dr && dr.left < er.right && dr.right > er.left && dr.top < er.bottom && dr.bottom > er.top,
    );
    const inView = Boolean(
      !dr || (dr.left >= -1 && dr.top >= -1 && dr.right <= window.innerWidth + 1 && dr.bottom <= window.innerHeight + 1),
    );
    return {
      ok: hits.every(Boolean) && !overlap && inView && document.documentElement.scrollWidth <= window.innerWidth + 1,
      hits,
      overlap,
      inView,
      overflowX: document.documentElement.scrollWidth - window.innerWidth,
      estop: { left: er.left, top: er.top, right: er.right, bottom: er.bottom },
      dock: dr ? { left: dr.left, top: dr.top, right: dr.right, bottom: dr.bottom, width: dr.width, height: dr.height } : null,
    };
  }, { allowOvl: allowOverlap });
  assert.equal(res.ok, true, `${label}：急停可达与视口边界检查失败 ${JSON.stringify(res)}`);
  return res;
}

/** 在页面里一次做完：展开到一半 → 按下看到的按钮 → 面板停住不滑走 → 松手点中。跨进程逐步点会受机器快慢影响。 */
async function pressWhileOpening(page, selector, label, holdMs = 32) {
  const hit = await page.evaluate(({ sel, hold }) => new Promise((resolve) => {
    document.getElementById("nav-hardware-status").click();
    const start = performance.now();
    const poll = () => {
      const dock = document.getElementById("job-progress-dock");
      const el = document.querySelector(sel);
      if (!dock || !el) return performance.now() - start > 2000 ? resolve({ found: false }) : requestAnimationFrame(poll);
      const r = el.getBoundingClientRect();
      const [x, y] = [r.left + r.width / 2, r.top + r.height / 2];
      const top = document.elementFromPoint(x, y);
      const morphing = dock.classList.contains("is-capsule-morphing");
      const hitTarget = el.contains(top);
      const init = { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0, clientX: x, clientY: y };
      top.dispatchEvent(new PointerEvent("pointerdown", init));
      setTimeout(() => {
        const now = el.getBoundingClientRect();
        const moved = Math.hypot(now.left - r.left, now.top - r.top);
        top.dispatchEvent(new PointerEvent("pointerup", init));
        document.elementFromPoint(x, y).closest("button")?.click();
        resolve({ found: true, morphing, hitTarget, moved });
      }, hold);
    };
    requestAnimationFrame(poll);
  }), { sel: selector, hold: holdMs });
  assert.equal(hit.found, true, `${label}：找不到按钮`);
  assert.equal(hit.morphing, true, `${label}：应在展开途中按下`);
  assert.equal(hit.hitTarget, true, `${label}：看到按钮的位置就能点中它`);
  assert.ok(hit.moved < 0.5, `${label}：按住时按钮不能滑走，实际移动 ${hit.moved}px`);
}

const env = await openAppEnv();

try {
  // ========================================================================
  // 1. 电脑 1440×900 完整主流程：起点重合、四帧截图、50ms 内点停下来/急停、半途收起与再打开不跳、
  //    动画中按顶栏急停清影、单→双任务不卡半截、“更多”自然增高、窗口缩放重排
  // ========================================================================
  {
    let offline = false;
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [JOB_A],
      handler(reqPath, body, state) {
        if (reqPath === "/api/jobs/stop-targets" && offline) {
          return { httpStatus: 503, body: { success: false } };
        }
        if (reqPath === "/api/workflow" && body.action === "cancel") {
          return { workflow_id: body.workflow_id, status: "cancelled" };
        }
        if (reqPath === "/api/safe-action" && body.action === "emergency_stop" && body.job_id) {
          return { job_id: body.job_id };
        }
        return null;
      },
    });
    try {
      await page.emulateMedia({ reducedMotion: "no-preference" });
      st.recent = [st.workflow("wf-cap-a", { status: "sending", display_name: "山野木牌", send_result: JOB_A })];
      await open("/");
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"));

      // 收起任务面板，准备从状态胶囊正式测量展开起点、四分之一、到位与收起中途
      await page.locator("#job-progress-minimize").click();
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });

      const capRect = await page.locator("#nav-hardware-status").evaluate((el) => {
        const r = el.getBoundingClientRect();
        return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height };
      });

      // 在打开前挂好同步观测器捕捉首帧起点矩形
      await page.evaluate(() => {
        window.__firstDockRect = null;
        const obs = new MutationObserver(() => {
          const el = document.getElementById("job-progress-dock");
          if (!el) return;
          const r = el.getBoundingClientRect();
          if (r.width > 0) {
            window.__firstDockRect = {
              left: r.left,
              top: r.top,
              right: r.right,
              bottom: r.bottom,
              width: r.width,
              height: r.height,
              morphing: el.classList.contains("is-capsule-morphing"),
            };
            obs.disconnect();
          }
        });
        obs.observe(document.body, { childList: true, subtree: true });
      });

      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await saveShot(page, "desk-stage-start.png");

      const firstRect = await page.evaluate(() => window.__firstDockRect);
      assert.ok(firstRect, "应捕获到展开首帧矩形");
      assert.equal(firstRect.morphing, true, "首帧应处于胶囊展开动画中");
      assert.ok(
        Math.abs(firstRect.left - capRect.left) <= 12
        && Math.abs(firstRect.top - capRect.top) <= 6
        && Math.abs(firstRect.width - capRect.width) <= 24,
        `展开起点应与胶囊重合 (cap=${JSON.stringify(capRect)}, first=${JSON.stringify(firstRect)})`,
      );

      // 展开四分之一处截一张并查急停
      await page.waitForTimeout(55);
      await assertEstopAndBounds(page, "电脑展开四分之一");
      await saveShot(page, "desk-stage-quarter.png");

      // 到位后查终点对齐、清空行内尺寸、截浅/深色图
      await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"), null, { timeout: 1500 });
      const settled = await assertEstopAndBounds(page, "电脑 1440 单任务到位");
      assert.ok(Math.abs(settled.dock.right - capRect.right) <= 2, `电脑终态右缘应齐胶囊 (${settled.dock.right} vs ${capRect.right})`);
      assert.ok(Math.abs(settled.dock.top - capRect.top) <= 2, `电脑终态上缘应齐胶囊 (${settled.dock.top} vs ${capRect.top})`);
      const clearedInline = await page.locator("#job-progress-dock").evaluate((el) => ({
        h: el.style.height,
        w: el.style.width,
        left: el.style.left,
      }));
      assert.deepEqual(clearedInline, { h: "", w: "", left: "" }, "到位后必须清空全部行内尺寸交回自然排版");
      await saveShot(page, "desk-stage-settled.png");
      await saveShot(page, "desk-single-light.png");

      // 电脑深色单任务截图（等待主题切换的 CSS 颜色过渡完成，避免拍到过渡中途帧）
      await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
      await page.waitForTimeout(200);
      await saveShot(page, "desk-single-dark.png");
      await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });
      await page.waitForTimeout(200);

      // “更多”展开后高度自然增长（不卡死在动画终态高度）
      const hBeforeMore = (await page.locator("#job-progress-dock").boundingBox()).height;
      await page.locator("#job-progress-more-0-toggle").click();
      await page.locator("#job-progress-gcode-0").waitFor({ state: "visible" });
      const hAfterMore = (await page.locator("#job-progress-dock").boundingBox()).height;
      assert.ok(hAfterMore > hBeforeMore + 40, `展开「更多」后面板高度应自然增高 (${hBeforeMore} -> ${hAfterMore})`);
      await page.locator("#job-progress-more-0-toggle").click();

      // 收起中途截图 + 影子属性与急停可达校验（先立即抓取存在中的影子层，避免慢机先跑完 250ms 收起动画）
      await page.locator("#job-progress-minimize").click();
      await page.locator(".m-ghost-layer").waitFor({ state: "attached", timeout: 2_000 });
      const ghostCheck = await page.evaluate(() => {
        const g = document.querySelector(".m-ghost-layer");
        const shell = g?.querySelector(".m-ghost-capsule-shell");
        if (!g || !shell) return null;
        return {
          ariaHidden: g.getAttribute("aria-hidden"),
          inert: Boolean(g.inert),
          pe: getComputedStyle(g).pointerEvents,
          hasId: Boolean(g.querySelector("[id]")),
          hasData: [...g.querySelectorAll("*")].some((n) => [...n.attributes].some((a) => a.name.startsWith("data-"))),
          width: shell.getBoundingClientRect().width,
        };
      });
      assert.ok(ghostCheck, "收起中途应存在胶囊缩回影子");
      assert.equal(ghostCheck.ariaHidden, "true");
      assert.equal(ghostCheck.inert, true);
      assert.equal(ghostCheck.pe, "none");
      assert.equal(ghostCheck.hasId, false);
      assert.equal(ghostCheck.hasData, false);
      await assertEstopAndBounds(page, "电脑收起中途");
      await saveShot(page, "desk-stage-closing.png");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1500 });

      // ====================================================================
      // 1b. 关键安全验收：展开后 50ms 内动画中直接点中“停下来”与“单台急停”，各只发一次正确请求
      // ====================================================================
      const cancelBefore = st.posts.filter((p) => p.path === "/api/workflow" && p.body.action === "cancel").length;
      await pressWhileOpening(page, "#job-progress-cancel-0", "展开途中点停下来");
      const cancelDlg = page.locator('[data-testid="app-dialog"]');
      await cancelDlg.waitFor({ state: "visible" });
      await cancelDlg.getByRole("button", { name: "取消加工" }).click();
      await page.waitForFunction(
        (prev) => document.querySelector("#job-progress-note")?.textContent?.includes("已请求取消") || prev,
        false,
        { timeout: 5000 },
      );
      assert.equal(
        st.posts.filter((p) => p.path === "/api/workflow" && p.body.action === "cancel").length,
        cancelBefore + 1,
        "展开 50ms 内点停下来应精确发出 1 次 workflow cancel",
      );

      // 收起再测 50ms 内点中底部单台急停 #job-progress-estop-0
      await page.locator("#job-progress-minimize").click();
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });
      const singleEstopBefore = st.posts.filter((p) => p.path === "/api/safe-action" && p.body.job_id === "job-cap-a").length;
      await pressWhileOpening(page, "#job-progress-estop-0", "展开途中按住单台急停 0.9 秒", 900);
      const estopDlg = page.locator('[data-testid="app-dialog"]');
      await estopDlg.waitFor({ state: "visible" });
      await estopDlg.getByRole("button", { name: "急停", exact: true }).click();
      await page.locator("#job-progress-note").filter({ hasText: "已发出急停指令" }).waitFor({ timeout: 5000 });
      assert.equal(
        st.posts.filter((p) => p.path === "/api/safe-action" && p.body.job_id === "job-cap-a").length,
        singleEstopBefore + 1,
        "展开 50ms 内点单台急停应精确发出 1 次 emergency_stop",
      );

      // ====================================================================
      // 1c. 展开中途与收起中途按顶栏急停：各只发一次，收起中途按急停立刻清影
      // ====================================================================
      await page.locator("#job-progress-minimize").click();
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });

      const topEstopBefore = st.posts.filter((p) => p.path === "/api/safe-action" && p.body.action === "emergency_stop" && !p.body.job_id).length;
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await page.waitForTimeout(40);
      await assertEstopAndBounds(page, "展开中途急停前");
      await page.locator("#nav-estop").click();
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor({ timeout: 5000 });
      assert.equal(
        st.posts.filter((p) => p.path === "/api/safe-action" && p.body.action === "emergency_stop" && !p.body.job_id).length,
        topEstopBefore + 1,
        "展开中途按顶栏急停只发一次",
      );
      await page.keyboard.press("Escape");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });

      // 收起中途按顶栏急停：影子立刻清除且只发一次
      // 刚按过急停时关闭的弹层不留影子，先收起再开一次，换成“按急停之后才打开”的面板
      await page.locator("#job-progress-minimize").click();
      await page.locator("#nav-hardware-status").click();
      await page.waitForFunction(() => document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing") === false);
      // 影子只活约 0.3 秒，跨进程逐步点会错过它，所以在页面里一次做完：收起 → 影子在屏 → 点到急停 → 影子已清
      const closingEstop = await page.evaluate(() => {
        const ghosts = () => document.querySelectorAll(".m-ghost-layer").length;
        document.getElementById("job-progress-minimize").click();
        return new Promise((resolve) => requestAnimationFrame(() => {
          const before = ghosts();
          const r = document.getElementById("nav-estop").getBoundingClientRect();
          const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest("[data-estop]");
          hit?.click();
          resolve({ before, hitId: hit?.id, after: ghosts() });
        }));
      });
      assert.deepEqual(closingEstop, { before: 1, hitId: "nav-estop", after: 0 }, "收起中途按急停必须立刻清掉影子");
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor({ timeout: 5000 });
      assert.equal(
        st.posts.filter((p) => p.path === "/api/safe-action" && p.body.action === "emergency_stop" && !p.body.job_id).length,
        topEstopBefore + 2,
        "收起中途按顶栏急停只发一次",
      );
      await page.keyboard.press("Escape");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });

      // 展开途中按到按钮的最终位置（此刻那里还是背景）：面板立刻到位、不会被当成点背景关掉，也不误发请求
      const postsBefore = st.posts.length;
      const early = await page.evaluate(() => new Promise((resolve) => {
        const pill = document.getElementById("nav-hardware-status");
        const open = () => { pill.click(); return new Promise((done) => requestAnimationFrame(done)); };
        const press = (x, y) => {
          const target = document.elementFromPoint(x, y);
          const init = { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0, clientX: x, clientY: y };
          target.dispatchEvent(new PointerEvent("pointerdown", init));
          target.dispatchEvent(new MouseEvent("mousedown", init));
          target.dispatchEvent(new MouseEvent("mouseup", init));
          return Boolean(target.closest("button"));
        };
        open().then(() => {
          const dock = document.getElementById("job-progress-dock");
          const morphing = dock.classList.contains("is-capsule-morphing");
          const wasButton = press(dock.getBoundingClientRect().left - 60, innerHeight / 2);
          requestAnimationFrame(() => resolve({
            morphing, wasButton,
            open: dock.isConnected,
            settled: !dock.classList.contains("is-capsule-morphing"),
          }));
        });
      }));
      assert.deepEqual(early, { morphing: true, wasButton: false, open: true, settled: true }, "展开途中按到背景应立刻到位且不关闭");
      assert.equal(st.posts.length, postsBefore, "这一下不发任何请求");
      await page.locator("#job-progress-minimize").click();
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });

      // ====================================================================
      // 1d. 半途收起、半途再点开：位置连续不跳变
      // ====================================================================
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await page.waitForTimeout(85);
      const midOpenCheck = await page.evaluate(() => {
        const dock = document.getElementById("job-progress-dock");
        const rBefore = dock.getBoundingClientRect();
        document.getElementById("job-progress-minimize").click();
        return new Promise((resolve) => {
          queueMicrotask(() => {
            const shell = document.querySelector(".m-ghost-capsule-shell");
            const rGhost = shell?.getBoundingClientRect() || null;
            resolve({
              hasReal: Boolean(document.getElementById("job-progress-dock")),
              rBefore: { left: rBefore.left, top: rBefore.top, width: rBefore.width, height: rBefore.height },
              rGhost: rGhost ? { left: rGhost.left, top: rGhost.top, width: rGhost.width, height: rGhost.height } : null,
            });
          });
        });
      });
      assert.equal(midOpenCheck.hasReal, false, "半途收起时真面板必须立刻卸载");
      assert.ok(midOpenCheck.rGhost, "半途收起必须创建缩回影子");
      assert.ok(
        Math.abs(midOpenCheck.rGhost.width - midOpenCheck.rBefore.width) <= 22
        && Math.abs(midOpenCheck.rGhost.height - midOpenCheck.rBefore.height) <= 36,
        `半途收起影子起点应接续当前展开位置不跳变 (${JSON.stringify(midOpenCheck)})`,
      );

      // 缩到一半立刻再点开：新面板从影子当前位置接着长，绝不闪回胶囊或跳到终态
      await page.waitForTimeout(85);
      const midReopenCheck = await page.evaluate(() => {
        const shell = document.querySelector(".m-ghost-capsule-shell");
        if (!shell) return { hasShell: false };
        const rShell = shell.getBoundingClientRect();
        document.getElementById("nav-hardware-status").click();
        return new Promise((resolve) => {
          queueMicrotask(() => {
            const dock = document.getElementById("job-progress-dock");
            const rDock = dock?.getBoundingClientRect() || null;
            resolve({
              hasShell: true,
              leftoverGhosts: document.querySelectorAll(".m-ghost-layer").length,
              rShell: { left: rShell.left, top: rShell.top, width: rShell.width, height: rShell.height },
              rDock: rDock ? { left: rDock.left, top: rDock.top, width: rDock.width, height: rDock.height } : null,
            });
          });
        });
      });
      assert.equal(midReopenCheck.hasShell, true);
      assert.equal(midReopenCheck.leftoverGhosts, 0, "半途再打开须立即接管并移除旧影子");
      assert.ok(midReopenCheck.rDock, "半途再打开须立即挂出新面板");
      assert.ok(
        Math.abs(midReopenCheck.rDock.width - midReopenCheck.rShell.width) <= 24
        && Math.abs(midReopenCheck.rDock.height - midReopenCheck.rShell.height) <= 40,
        `半途再打开新面板首帧应紧贴影子当前位置不跳 (${JSON.stringify(midReopenCheck)})`,
      );

      // 动画期间单任务切换为双任务：不卡半截，最终平滑落位为双任务宽度 md(568)
      st.jobs = [JOB_A, JOB_B];
      await wake(page);
      await page.locator("#job-progress-estop-1").waitFor({ state: "visible" });
      await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"), null, { timeout: 2000 });
      const doubleSettled = await assertEstopAndBounds(page, "电脑 1440 双任务");
      assert.ok(doubleSettled.dock.width >= 540, `双任务应切到 md 宽 (${doubleSettled.dock.width})`);
      await saveShot(page, "desk-double-light.png");

      // 断线与状态未知
      offline = true;
      await wake(page);
      await page.locator("#job-progress-dock").getByText(/状态未知，机器可能/).waitFor();
      await assertEstopAndBounds(page, "电脑断线状态未知");
      await saveShot(page, "desk-offline-light.png");
      offline = false;

      // 窗口缩放：1440×900 -> 960×640 -> 540×640，始终不出屏、不压急停
      st.jobs = [JOB_A];
      await wake(page);
      await page.locator("#job-progress-estop-1").waitFor({ state: "detached" });
      await page.setViewportSize({ width: 960, height: 640 });
      await page.waitForTimeout(120);
      await assertEstopAndBounds(page, "电脑缩放 960×640 单任务");
      await saveShot(page, "desk-960-single.png");

      await page.setViewportSize({ width: 540, height: 640 });
      await page.waitForTimeout(120);
      await assertEstopAndBounds(page, "电脑极窄 540×640 往里收不压急停");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========================================================================
  // 2. 必须关气泵（不可收起）、走边框、外部占用、报警、空跑、发送中切面板
  // ========================================================================
  {
    const nowSec = Math.floor(Date.now() / 1000);
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [],
      airOff: [{ job_id: "job-air", target: "192.0.2.10:23", manual_air_off_hint: "请检查并关闭吹气泵" }],
      handler(reqPath, body, state) {
        if (reqPath === "/api/jobs/acknowledge-stop") {
          state.airOff = [];
          return { acknowledged: true };
        }
        if (reqPath.endsWith("/approve")) {
          state.approvals = [];
          return { result: state.workflow("wf-ap-cap", { status: "sending", send_result: JOB_A }) };
        }
        if (reqPath === "/api/workflow" && body.action === "status" && body.workflow_id === "wf-ap-cap") {
          return state.workflow("wf-ap-cap", { status: "sending", send_result: { ...JOB_A, running: true } });
        }
        return null;
      },
    });
    try {
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await open("/");
      const emergencyBar = page.locator("#emergency-alert-bar");
      await emergencyBar.waitFor({ state: "visible" });
      assert.equal(await page.locator("#job-progress-dock").count(), 0, "气泵提醒改由顶部红条显示，任务面板不再自动弹开盖住导航");
      assert.equal(await emergencyBar.locator('[aria-label="关闭"], [data-testid="alert-close"]').count(), 0, "必须关气泵时红条不得显示关闭按钮");
      await page.keyboard.press("Escape");
      await page.mouse.click(40, 400);
      assert.equal(await emergencyBar.isVisible(), true, "必须关气泵时 Esc 与点击空白处都不可关闭顶部红条");
      await saveShot(page, "desk-airoff-light.png");
      await page.getByTestId("emergency-primary-action").click();
      await page.getByTestId("app-dialog").locator('[data-dialog-action="confirm"]').click();
      await emergencyBar.waitFor({ state: "detached" });

      // 空跑：显示“空跑，不出光”，不压顶栏空跑胶囊与急停
      st.jobs = [JOB_A];
      st.recent = [st.workflow("wf-cap-a", { status: "sending", display_name: "空跑木牌", send_result: { ...JOB_A, dry_run: true } })];
      await wake(page);
      await page.locator("#job-progress-dock").getByText("空跑，不出光").waitFor({ state: "visible" });
      await assertEstopAndBounds(page, "电脑空跑单任务");

      // 走边框
      st.jobs = [{ ...JOB_A, job_id: "framing-cap", workflow_id: "framing-cap" }];
      await wake(page);
      await page.locator("#job-progress-pause-0").waitFor({ state: "visible" });
      await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"));
      await assertEstopAndBounds(page, "电脑走边框");

      // 外部占用
      st.jobs = [];
      st.live = { state: "Run", label_zh: "外部雕刻中", raw: "<Run>", non_idle: true, local_active: false, target_key: "network:192.0.2.10:23" };
      await open("/");
      await page.locator("#job-external-live-card").waitFor({ state: "visible" });
      await assertEstopAndBounds(page, "电脑外部占用");

      // 报警：默认不自动弹，点胶囊后从胶囊展开
      st.live = { state: "Alarm", label_zh: "雕刻机报警", raw: "<Alarm>", non_idle: true, local_active: false, target_key: "network:192.0.2.10:23" };
      await open("/");
      assert.equal(await page.locator("#job-progress-dock").count(), 0, "报警态默认不自动弹任务面板");
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-external-live-card").waitFor({ state: "visible" });
      await assertEstopAndBounds(page, "电脑报警态手动展开");

      // 发送中（SendOverlay）切到任务面板（无双影）
      st.live = null;
      st.jobs = [JOB_A];
      st.approvals = [{
        approval_id: "ap-cap",
        status: "pending",
        created_at: nowSec,
        kind: "workflow_confirm_send",
        target_record: "wf-ap-cap",
        source: "gateway",
        digest: "c".repeat(64),
        summary: "胶囊切换测试",
        expires_at: nowSec + 120,
        target: { mode: "network", label: JOB_A.target },
      }];
      await open("/");
      await page.locator("#approval-card").waitFor({ state: "visible" });
      await page.locator("#approval-card").getByRole("checkbox").check();
      await page.locator("#approval-approve").click();
      await page.locator("#send-overlay").waitFor({ state: "visible" });
      await page.locator("#send-overlay").getByRole("button", { name: "查看任务" }).click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      assert.equal(await page.locator(".m-ghost-layer").count(), 0, "发送面板同刻切到任务面板不得残留双影");
      await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"));
      await assertEstopAndBounds(page, "发送中切到任务面板");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========================================================================
  // 3. 减少动态效果：直接停靠到位，无展开动画、无收起影子
  // ========================================================================
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [JOB_A],
    });
    try {
      // openApp 默认 reducedMotion: "reduce"
      await open("/");
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await page.locator("#job-progress-minimize").click();
      assert.equal(await page.locator(".m-ghost-layer").count(), 0, "减少动态效果收起不产生影子");
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      assert.equal(
        await page.locator("#job-progress-dock").evaluate((el) => el.classList.contains("is-capsule-morphing")),
        false,
        "减少动态效果展开直接到位，不进入动画态",
      );
      await assertEstopAndBounds(page, "减少动态效果直接到位");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========================================================================
  // 4. 手机竖屏 390 / 360（左右留 14px，状态行往下展开，不压急停）与手机横屏（保持原样）
  // ========================================================================
  for (const cfg of [
    { name: "phone-390", viewport: PHONES.portrait, jobs: [JOB_A], theme: "light", landscape: false },
    { name: "phone-360", viewport: PHONES.small, jobs: [JOB_A, JOB_B], theme: "dark", landscape: false },
    { name: "phone-landscape", viewport: PHONES.landscape, jobs: [JOB_A], theme: "light", landscape: true },
  ]) {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: cfg.viewport,
      touch: true,
      theme: cfg.theme,
      jobs: cfg.jobs,
    });
    try {
      await page.emulateMedia({ reducedMotion: "no-preference" });
      st.recent = [st.workflow("wf-cap-a", { status: "sending", display_name: "山野木牌", send_result: JOB_A })];
      await open("/");

      if (cfg.landscape) {
        // 手机横屏默认收起，点胶囊打开时保持普通底部 Sheet（不走胶囊模式）
        await page.locator("#nav-hardware-status").click();
        await page.locator("#job-progress-dock").waitFor({ state: "visible" });
        const isCapsule = await page.locator("#job-progress-dock").evaluate((el) => el.classList.contains("m-sheet-capsule"));
        assert.equal(isCapsule, false, "手机横屏保持现有样子，不做胶囊展开");
        // 等待普通底部弹层的进场动画落位后再校验底部视口边界
        await page.locator("#job-progress-dock").evaluate(async (el) => {
          await Promise.allSettled(el.getAnimations().map((a) => a.finished));
        });
        await assertEstopAndBounds(page, "手机横屏");
        await saveShot(page, "phone-landscape.png");
      } else {
        await page.locator("#job-progress-dock").waitFor({ state: "visible" });
        await page.waitForFunction(() => !document.getElementById("job-progress-dock")?.classList.contains("is-capsule-morphing"));
        const bounds = await assertEstopAndBounds(page, cfg.name);
        assert.ok(Math.abs(bounds.dock.left - 14) <= 1.5, `${cfg.name} 左边距应为 14px (${bounds.dock.left})`);
        assert.ok(
          Math.abs(bounds.dock.width - (cfg.viewport.width - 28)) <= 2,
          `${cfg.name} 左右各留 14px，宽度应为 ${cfg.viewport.width - 28} (${bounds.dock.width})`,
        );
        assert.ok(bounds.dock.top >= bounds.estop.bottom + 6, `${cfg.name} 顶部不得压急停`);

        if (cfg.name === "phone-390") {
          await saveShot(page, "phone-390-light.png");
          await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
          await page.waitForTimeout(200);
          await saveShot(page, "phone-390-dark.png");
          await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });
          await page.waitForTimeout(200);
          await page.locator("#job-progress-minimize").click();
          await page.waitForTimeout(70);
          await saveShot(page, "phone-390-closing.png");
          await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 1000 });
        } else {
          await saveShot(page, "phone-360-double.png");
        }
      }

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  console.log("RUN_CAPSULE_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
