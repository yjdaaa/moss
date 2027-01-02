// 紧急提醒「全站唯一顶部红条」浏览器验收测试（逐条覆盖 alert-checklist.md 18 条及 3 条红线）：
// 1. 全站切页常驻且唯一（首页/画板/材料/设备/设置/全部作品，含前进后退），四处旧告警彻底不重复；
// 2. 同机多类排序（停机未确认 > 气泵 > 报警）+ “还有 N 条”展开全部处理，不吞条；
// 3. 多台机器标清机器名和地址，确认 A 只作用于 A，B 保持不受影响；
// 4. 处理完一条后防连点保护（data-swap-guard）避免误触顶上来的下一条按钮，焦点不丢到 body；
// 5. 确认中忙碌锁重复提交，失败/超时保留红条并写明原因，绝不先消失再请求；
// 6. can_acknowledge_stop=false（只读/手机端）显示“请在电脑端确认”且无假按钮；
// 7. 轮询失败不清空已有红条，刷新页面后端仍有未确认项时重新出现；
// 8. 打开普通弹窗、开刻确认框、审批、AI 预览、发送遮罩、Picker 下拉、全局搜索时：
//    红条位于遮罩之上看得见、点得到、键盘 Tab 可达、不关弹窗、不抢输入焦点，且弹窗避让不挡；
//    红条出现/消失时「开始雕刻 / 确认开刻 / 同意」纵向偏移为 0px（不顶到指针下误触）；
// 9. 急停按钮（#nav-estop / #app-dialog-estop）5 点可达，红条不发急停；
// 10. 任务面板不因气泵自动弹开、发送遮罩不被气泵压掉、面板保留按机器停止/急停；
// 11. 报警解除沿用禁用条件与原因；读屏播报仅在最急条变化时更新，计数变化不反复播报；
// 12. 多宽度（1440 / 1024 / 768 竖放平板 / 390 手机 / 844×390 横屏手机）与深色主题零溢出且按钮 ≥44px。
// Run: node scripts/test-frontend-browser.mjs tests/emergency-bar.browser.mjs
import assert from "node:assert/strict";
import { openApp as openFixture, openAppEnv, PHONES } from "./_appFixture.mjs";

async function openApp(env, options) {
  const app = await openFixture(env, options);
  const rate = Number(process.env.MOSS_EMERGENCY_CPU_RATE || 1);
  if (rate > 1) {
    const session = await app.context.newCDPSession(app.page);
    await session.send("Emulation.setCPUThrottlingRate", { rate });
  }
  return app;
}

const MACHINES = [
  { machine_id: "m-a", display_name: "客厅雕刻机", target: "network:192.0.2.10:23", addresses: ["network:192.0.2.10:23"] },
  { machine_id: "m-b", display_name: "书房雕刻机", target: "network:192.0.2.11:23", addresses: ["network:192.0.2.11:23"] },
  { machine_id: "m-c", display_name: "阳台雕刻机", target: "network:192.0.2.12:23", addresses: ["network:192.0.2.12:23"] },
];

const wake = (page) => page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));

async function assertEstopReachable(page, label) {
  const ok = await page.evaluate(() => {
    const el = document.getElementById("app-dialog-estop") || document.getElementById("nav-estop");
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) return false;
    const inset = 6;
    return [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + inset, r.top + inset],
      [r.right - inset, r.top + inset],
      [r.left + inset, r.bottom - inset],
      [r.right - inset, r.bottom - inset],
    ].every(([x, y]) => {
      const top = document.elementFromPoint(x, y);
      return Boolean(top && el.contains(top));
    });
  });
  assert.equal(ok, true, `${label}：急停中心与四角必须直接可点`);
}

async function assertBarHitTestable(page, label) {
  const ok = await page.evaluate(() => {
    const bar = document.getElementById("emergency-alert-bar");
    const btn = bar?.querySelector('[data-testid="emergency-primary-action"], [data-testid="emergency-more-toggle"]');
    const el = btn || bar;
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) return false;
    const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return Boolean(top && bar.contains(top));
  });
  assert.equal(ok, true, `${label}：紧急红条必须位于遮罩之上且直接可点`);
}

const env = await openAppEnv();
try {
  // =========================================================================
  // 1. 桌面全场景：唯一性、多类排序与展开、多机不串、防误点、失败/超时、轮询失败、刷新恢复、读屏、任务面板不自动弹开
  // =========================================================================
  {
    const ackCalls = [];
    let failNextAck = "";
    let holdAck = null;
    let failStopTargets = false;
    let canAckStop = true;

    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [
        { job_id: "halt-a", state: "unknown", confirm_token: "stop", target: "192.0.2.10:23" },
        { job_id: "halt-b", state: "unknown", confirm_token: "stop", target: "192.0.2.11:23" },
      ],
      airOff: [
        { job_id: "air-c", target: "192.0.2.12:23", confirm_token: "air", manual_air_off_hint: "连接中断，请手动关闭气泵" },
      ],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath === "/api/jobs/stop-targets") {
          if (failStopTargets) return { httpStatus: 500, body: { success: false, result: "后端重启中" } };
          return {
            jobs: state.jobs,
            manual_air_off_alerts: state.airOff,
            can_acknowledge_stop: canAckStop,
          };
        }
        if (reqPath === "/api/jobs/acknowledge-stop") {
          ackCalls.push(body);
          if (holdAck) {
            return holdAck.promise.then(() => {
              state.jobs = state.jobs.filter((j) => j.job_id !== body.job_id);
              state.airOff = state.airOff.filter((a) => a.job_id !== body.job_id);
              return { acknowledged: true, air_off_acknowledged: false };
            });
          }
          if (failNextAck) {
            const msg = failNextAck;
            failNextAck = "";
            return { httpStatus: 500, body: { success: false, result: msg } };
          }
          state.jobs = state.jobs.filter((j) => j.job_id !== body.job_id);
          const airBefore = state.airOff.length;
          state.airOff = state.airOff.filter((a) => a.job_id !== body.job_id);
          return { acknowledged: true, air_off_acknowledged: state.airOff.length !== airBefore };
        }
        return null;
      },
    });
    try {
      await open("/");
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });

      // 清单 #1 & #12 & #18：任务面板不自动弹开，首页/设备/AlertStack 无旧红卡重复，红条无关闭叉号且 Esc 不消失
      assert.equal(await page.locator("#job-progress-dock").count(), 0, "有气泵提醒时任务面板不得自动弹开盖住导航");
      assert.equal(await page.locator('[data-banner-kind="halt"], [data-banner-kind="air-off"], [data-banner-kind="alarm"]').count(), 0, "首页横条不再渲染三类红卡");
      assert.equal(await page.locator("#alert-stack [data-category='manual-air-off'], #alert-stack [data-category='job-abnormal']").count(), 0, "AlertStack 不再重复显示停机与气泵红卡");
      assert.equal(await bar.locator('[aria-label="关闭"], [data-testid="alert-close"]').count(), 0, "红条不提供关闭叉号");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(120);
      assert.equal(await bar.isVisible(), true, "按 Esc 红条不得消失");

      // 清单 #1：切到各页 + 前进后退，全站唯一且始终可见
      for (const path of ["/draw", "/material-lab", "/device", "/settings", "/?p=works"]) {
        await page.evaluate((to) => {
          history.pushState({}, "", to);
          dispatchEvent(new PopStateEvent("popstate"));
        }, path);
        await page.waitForTimeout(150);
        assert.equal(await bar.count(), 1, `${path}：全站有且仅有一条顶部红条`);
        assert.equal(await bar.isVisible(), true, `${path}：切页后红条仍在`);
        if (path === "/device") {
          assert.equal(await page.locator('[data-testid="device-alert-air"], [data-testid="device-alert-halt"], [data-testid="device-alert-alarm"]').count(), 0, "设备页不再渲染旧 LaserAlerts 红卡");
        }
      }
      await page.goBack();
      await page.waitForTimeout(120);
      assert.equal(await bar.isVisible(), true, "浏览器后退后红条仍在");
      await open("/");
      await bar.waitFor({ state: "visible" });

      // 清单 #12 & #13：手动点顶栏胶囊打开任务面板时，面板保留机器状态与按机器急停按钮，不重复红条警告文案
      await page.locator("#nav-hardware-status").click();
      const dock = page.locator("#job-progress-dock");
      await dock.waitFor({ state: "visible", timeout: 5_000 });
      assert.equal(await dock.locator("#job-progress-estop-0").isEnabled(), true, "面板保留按机器分的急停按钮");
      assert.equal(await dock.locator("#job-progress-estop-1").isEnabled(), true, "多台机器每台保留各自急停按钮");
      assert.equal(await dock.locator("#job-progress-ack-0, #job-air-off-alert-0").count(), 0, "任务面板不重复红条确认按钮");
      assert.doesNotMatch(await dock.innerText(), /请到机器旁检查/, "任务面板不重复红条警告文案");
      await dock.locator("#job-progress-minimize").click();
      await dock.waitFor({ state: "detached" });

      // 清单 #2 & #3：主条显示最急的 halt-a（含机器名与地址），展开“还有 2 条”可见其余 2 条（合计 3 条，不重复也不吞条）
      assert.match(await bar.innerText(), /客厅雕刻机（192\.0\.2\.10:23）/);
      await page.getByTestId("emergency-more-toggle").click();
      const drawer = page.getByTestId("emergency-alert-list");
      await drawer.waitFor({ state: "visible" });
      assert.equal(await drawer.locator('[data-testid="emergency-alert-item"]').count(), 2, "展开后列出其余 2 条，不重复第 1 条");
      assert.equal(await bar.locator('button[data-alert-id]').count(), 3, "主条 + 展开列表共含全部 3 条可操作按钮");
      assert.match(await drawer.innerText(), /书房雕刻机（192\.0\.2\.11:23）/);
      assert.match(await drawer.innerText(), /阳台雕刻机（192\.0\.2\.12:23）/);
      // 收起展开列表
      await page.getByTestId("emergency-more-toggle").click();

      // 清单 #16：读屏播报只在最急条变化时更新，计数变化（新增次急的报警）不改播报文字
      const liveTextBefore = await page.getByTestId("emergency-alert-live").textContent();
      assert.match(liveTextBefore || "", /停机结果未确认|已经按了急停/);
      st.live = { state: "Alarm", unlock_token: "alarm", raw: "<Alarm|Pn:E>", pins: "E", non_idle: true, target_key: "network:192.0.2.10:23" };
      await wake(page);
      await page.getByTestId("emergency-more-toggle").filter({ hasText: "还有 3 条" }).waitFor({ timeout: 5_000 });
      assert.equal(await page.getByTestId("emergency-alert-live").textContent(), liveTextBefore, "仅计数增加时不得反复改写读屏播报");
      st.live = null;

      // 清单 #7：单次轮询失败时已有红条绝不消失
      failStopTargets = true;
      await wake(page);
      await page.waitForTimeout(300);
      assert.equal(await bar.isVisible(), true, "轮询失败时已有提醒不得消失");
      failStopTargets = false;

      // 清单 #5：确认失败时保留红条并写明原因，绝不先消失再请求
      failNextAck = "设备正在忙碌，暂时无法确认";
      await page.getByTestId("emergency-primary-action").click();
      const dlgFail = page.getByTestId("app-dialog");
      await dlgFail.waitFor();
      await dlgFail.locator('[data-dialog-action="confirm"]').click();
      await dlgFail.waitFor({ state: "detached" });
      await page.getByTestId("emergency-alert-error").filter({ hasText: "设备正在忙碌" }).waitFor({ timeout: 5_000 });
      assert.equal(await bar.isVisible(), true, "确认失败必须保留红条");
      assert.equal(ackCalls.at(-1)?.job_id, "halt-a");

      // 清单 #5（忙碌防重发）& #3（多机只清 A 不动 B）& #4（换条防连点保护与焦点不丢）
      let releaseAck;
      holdAck = { promise: new Promise((resolve) => { releaseAck = resolve; }) };
      await page.getByTestId("emergency-primary-action").click();
      const dlgOk = page.getByTestId("app-dialog");
      await dlgOk.waitFor();
      const callsInFlight = ackCalls.length;
      const started = page.waitForRequest((req) => req.url().endsWith("/api/jobs/acknowledge-stop"));
      await dlgOk.locator('[data-dialog-action="confirm"]').click();
      await started;
      await dlgOk.waitFor({ state: "detached" });
      // 请求在途中按钮禁用，再次点击不得重发
      assert.equal(await page.getByTestId("emergency-primary-action").isDisabled(), true, "确认进行中按钮必须禁用");
      await page.getByTestId("emergency-primary-action").click({ force: true });
      assert.equal(ackCalls.length, callsInFlight + 1, "忙碌期间不得重复提交");
      releaseAck();
      holdAck = null;

      // halt-a 清除后，halt-b（书房雕刻机）顶上；立即处于防误点保护态，连点不触发确认框
      await bar.filter({ hasText: "书房雕刻机（192.0.2.11:23）" }).waitFor({ timeout: 5_000 });
      const guarded = await page.getByTestId("emergency-primary-action").getAttribute("data-swap-guard");
      assert.equal(guarded, "true", "换条后同位置主按钮必须进入防误点保护");
      assert.equal(await page.getByTestId("emergency-primary-action").isDisabled(), true, "防误点保护期按钮不可点");
      // 焦点不得掉回 body（应留在红条区域内）
      const activeTag = await page.evaluate(() => document.activeElement?.id || document.activeElement?.tagName);
      assert.notEqual(activeTag, "BODY", "处理完一条后焦点不得丢失到 body");
      // 等保护期结束再确认 halt-b，确认后 air-b 仍在（多机/多类不串）
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );
      await page.getByTestId("emergency-primary-action").click();
      await page.getByTestId("app-dialog").locator('[data-dialog-action="confirm"]').click();
      await bar.filter({ hasText: "请手动关闭气泵" }).waitFor({ timeout: 5_000 });
      assert.equal(ackCalls.at(-1)?.job_id, "halt-b", "确认书房机只提交 halt-b");

      // 清单 #8：刷新页面，后端仍有 air-b，红条重新出现
      await page.reload({ waitUntil: "domcontentloaded" });
      await bar.filter({ hasText: "请手动关闭气泵" }).waitFor({ timeout: 10_000 });

      // 清单 #6：不可确认（can_acknowledge_stop=false）显示“请在电脑端确认”且无假按钮
      canAckStop = false;
      await wake(page);
      await bar.filter({ hasText: "请在电脑端确认" }).waitFor({ timeout: 5_000 });
      assert.equal(await page.getByTestId("emergency-primary-action").count(), 0, "不可确认时不得显示假按钮");

      assert.equal(st.posts.filter((p) => p.body?.action === "emergency_stop").length, 0, "红条自身绝不发急停");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // =========================================================================
  // 2. 清单 #9 & #10 & 不能发生 #3：弹窗打开时红条在遮罩上可达/键盘 Tab 可达/不关弹窗，且「确认开刻 / 开始雕刻」0px 偏移
  // =========================================================================
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [],
      airOff: [],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath.endsWith("/approve")) {
          state.approvals = [];
          return {
            result: state.workflow("wf-emg-send", {
              status: "sending",
              send_result: { running: true, lines_sent: 10, total_lines: 100, mode: "network", target: "192.0.2.10:23" },
            }),
          };
        }
        if (reqPath === "/api/workflow" && body?.action === "status" && body?.workflow_id === "wf-emg-send") {
          return state.workflow("wf-emg-send", {
            status: "sending",
            send_result: { running: true, lines_sent: 10, total_lines: 100, mode: "network", target: "192.0.2.10:23" },
          });
        }
        return null;
      },
    });
    try {
      await open("/");
      // 打开写字弹层 + 点「开始雕刻」弹出确认框
      await page.getByTestId("home-make-text").click();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor({ timeout: 10_000 });
      const makeBtnBefore = await page.getByTestId("make-primary-btn").boundingBox();
      await page.getByTestId("make-primary-btn").click();
      const confirmDlg = page.getByTestId("app-dialog");
      await confirmDlg.waitFor();
      const confirmBtnBefore = await confirmDlg.locator('[data-dialog-action="confirm"]').boundingBox();

      // 确认框开着时突发紧急提醒（气泵未关）：
      st.airOff = [{ job_id: "air-modal-1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "连接中断，请手动关闭气泵" }];
      await wake(page);
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });
      await page.waitForTimeout(150);

      // (a) 红条在确认框遮罩之上看得见、点得到，且没有关掉确认框，没有抢走确认框焦点
      await assertBarHitTestable(page, "开刻确认框打开时");
      await assertEstopReachable(page, "开刻确认框 + 紧急红条");
      assert.equal(await confirmDlg.isVisible(), true, "红条出现不得关掉已打开的确认框");
      const focusedInsideDlg = await page.evaluate(() =>
        Boolean(document.querySelector('[data-testid="app-dialog"]')?.contains(document.activeElement)),
      );
      assert.equal(focusedInsideDlg, true, "红条出现不得抢走确认框焦点");

      // (b) 不能发生 #3：红条出现时「确认开刻」按钮和「开始雕刻」按钮纵向偏移 ≤ 1px，不会顶到指针下误触
      const confirmBtnAfter = await confirmDlg.locator('[data-dialog-action="confirm"]').boundingBox();
      assert.ok(
        Math.abs(confirmBtnAfter.y - confirmBtnBefore.y) <= 1,
        `红条出现时「确认开刻」不得位移（before=${confirmBtnBefore.y}, after=${confirmBtnAfter.y}）`,
      );
      const makeBtnAfter = await page.getByTestId("make-primary-btn").boundingBox();
      assert.ok(
        Math.abs(makeBtnAfter.y - makeBtnBefore.y) <= 1,
        `红条出现时「开始雕刻」不得位移（before=${makeBtnBefore.y}, after=${makeBtnAfter.y}）`,
      );

      // (c) 键盘 Tab 在确认框打开时也能到达红条按钮
      let reachedBarByTab = false;
      for (let i = 0; i < 12; i += 1) {
        await page.keyboard.press("Tab");
        const inBar = await page.evaluate(() =>
          Boolean(document.getElementById("emergency-alert-bar")?.contains(document.activeElement)),
        );
        if (inBar) {
          reachedBarByTab = true;
          break;
        }
      }
      assert.equal(reachedBarByTab, true, "打开确认框时键盘 Tab 必须能到达红条按钮");

      // 关确认框和弹层，打开全局搜索：红条仍在遮罩之上且不挡搜索框
      await page.keyboard.press("Escape");
      await confirmDlg.waitFor({ state: "detached" });
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      await page.getByTestId("top-search-btn").click();
      const gSearch = page.getByTestId("global-search-modal");
      await gSearch.waitFor();
      await assertBarHitTestable(page, "全局搜索打开时");
      const [barBox, searchBox] = await Promise.all([bar.boundingBox(), gSearch.boundingBox()]);
      assert.ok(searchBox.y >= barBox.y + barBox.height - 1, `全局搜索应避让红条（barBottom=${barBox.y + barBox.height}, searchTop=${searchBox.y}）`);
      await page.keyboard.press("Escape");
      await gSearch.waitFor({ state: "detached" });

      // 清单 #9（审批弹窗 + 0px 防误触）& #12（发送遮罩不被气泵压掉）& #15（有运行任务时报警解除禁用并说明原因）
      st.airOff = [];
      await wake(page);
      await bar.waitFor({ state: "detached", timeout: 5_000 });
      const nowSec = Math.floor(Date.now() / 1000);
      st.approvals = [{
        approval_id: "ap-emg-1",
        status: "pending",
        created_at: nowSec,
        kind: "workflow_confirm_send",
        target_record: "wf-emg-send",
        source: "gateway",
        digest: "a".repeat(64),
        summary: "审批防误触测试",
        expires_at: nowSec + 120,
        target: { mode: "network", label: "192.0.2.10:23" },
      }];
      await wake(page);
      const apCard = page.locator("#approval-card");
      await apCard.waitFor({ state: "visible", timeout: 10_000 });
      const approveBefore = await page.locator("#approval-approve").boundingBox();
      // 审批卡开着时突发紧急提醒（气泵未关）：红条可达、审批卡不关、同意按钮纵向位移 ≤ 1px
      st.airOff = [{ job_id: "air-ap-1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "请手动关闭气泵" }];
      await wake(page);
      await bar.waitFor({ state: "visible", timeout: 5_000 });
      await page.waitForTimeout(150);
      await assertBarHitTestable(page, "审批弹窗打开时");
      await assertEstopReachable(page, "审批弹窗 + 紧急红条");
      assert.equal(await apCard.isVisible(), true, "红条出现不得关掉审批弹窗");
      const approveAfter = await page.locator("#approval-approve").boundingBox();
      assert.ok(
        Math.abs(approveAfter.y - approveBefore.y) <= 1,
        `红条出现时「同意」按钮不得位移（before=${approveBefore.y}, after=${approveAfter.y}）`,
      );
      // 同意进入发送进度窗（SendOverlay）：气泵红条仍在顶部，绝不压掉发送遮罩（清单 #12）
      await apCard.getByRole("checkbox").check();
      await page.locator("#approval-approve").click();
      await page.locator("#send-overlay").waitFor({ state: "visible", timeout: 10_000 });
      await assertBarHitTestable(page, "发送遮罩打开时");
      assert.equal(await page.locator("#send-overlay").isVisible(), true, "发送进度窗不再被气泵提醒压掉");

      // 清单 #15：机器报警同时有运行任务 → 红条“解除报警”沿用禁用条件并给出原因
      st.airOff = [];
      st.jobs = [{
        job_id: "job-run-busy",
        workflow_id: "wf-emg-send",
        state: "running",
        phase: "streaming",
        mode: "network",
        target: "192.0.2.10:23",
        lines_sent: 10,
        total_lines: 100,
      }];
      st.live = { state: "Alarm", unlock_token: "alarm", raw: "<Alarm>", non_idle: true, target_key: "network:192.0.2.10:23" };
      await wake(page);
      await bar.filter({ hasText: "雕刻机报警了" }).waitFor({ timeout: 5_000 });
      const unlockBtn = page.getByTestId("emergency-primary-action");
      assert.equal(await unlockBtn.isDisabled(), true, "有任务运行时解除报警按钮必须禁用");
      assert.match(await unlockBtn.getAttribute("title") || await bar.innerText(), /正在加工|发送指令中|禁用|锁定/);
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // =========================================================================
  // 3. 清单 #10/#11/#12：多宽度（390 竖屏 / 844×390 横屏 / 768 平板 / 1024）与深色主题布局、热区 ≥44px、急停直达、发送遮罩不被气泵压掉
  // =========================================================================
  const VIEWPORTS = [
    { name: "desktop-1024-dark", viewport: { width: 1024, height: 768 }, theme: "dark", touch: false },
    { name: "tablet-768", viewport: { width: 768, height: 1024 }, theme: "light", touch: true },
    { name: "phone-390", viewport: PHONES.portrait, theme: "light", touch: true },
    { name: "phone-landscape", viewport: PHONES.landscape, theme: "dark", touch: true },
  ];
  for (const cfg of VIEWPORTS) {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: cfg.viewport,
      theme: cfg.theme,
      touch: cfg.touch,
      airOff: [
        { job_id: "air-vp-1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "连接中断，请手动关闭气泵" },
        { job_id: "air-vp-2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "连接中断，请手动关闭气泵" },
      ],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath.endsWith("/approve")) {
          state.approvals = [];
          return {
            result: state.workflow("wf-emg-send", {
              status: "sending",
              send_result: { running: true, lines_sent: 10, total_lines: 100, mode: "network", target: "192.0.2.10:23" },
            }),
          };
        }
        if (reqPath === "/api/workflow" && body?.action === "status" && body?.workflow_id === "wf-emg-send") {
          return state.workflow("wf-emg-send", {
            status: "sending",
            send_result: { running: true, lines_sent: 10, total_lines: 100, mode: "network", target: "192.0.2.10:23" },
          });
        }
        return null;
      },
    });
    try {
      await open("/");
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });
      await assertEstopReachable(page, cfg.name);
      const metrics = await page.evaluate(() => {
        const b = document.getElementById("emergency-alert-bar");
        const act = b.querySelector('[data-testid="emergency-primary-action"]');
        const r = b.getBoundingClientRect();
        const ar = act?.getBoundingClientRect();
        const topBar = document.querySelector(".m-top")?.getBoundingClientRect();
        return {
          overflowX: document.documentElement.scrollWidth - window.innerWidth,
          barTop: r.top,
          barBottom: r.bottom,
          barRight: r.right,
          winW: window.innerWidth,
          topBarBottom: topBar?.bottom ?? 0,
          actH: ar?.height ?? 0,
          actW: ar?.width ?? 0,
        };
      });
      assert.ok(metrics.overflowX <= 1, `${cfg.name}：不得横向溢出 (${metrics.overflowX})`);
      assert.ok(metrics.barRight <= metrics.winW + 1, `${cfg.name}：红条不得超出视口右缘`);
      if (cfg.touch) {
        assert.ok(metrics.actH >= 44 && metrics.actW >= 44, `${cfg.name}：触屏按钮 ≥44px (${metrics.actW}×${metrics.actH})`);
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // =========================================================================
  // 4. 返工必改端到端完整点击验证（场景 1～4）：
  //    ① 同 jobId 停稳+气泵合为一条第 1 档，单按钮「已确认停稳并关气泵」，确认框写全两件事，一次提交只清同 jobId、不动他机；
  //    ② 可续雕温和取消未进停稳红条但同 jobId 仍属 stateUnknown 时，气泵确认框同样写全停稳与气泵；
  //    ③ 异 jobId 同机器（含 NETWORK: 前缀与缺省端口）：先点气泵只问气泵且停稳必保留；再点停稳写明含气泵并连带清同机气泵；
  //    ④ 不同机器互不影响。
  // =========================================================================
  {
    const ackCalls = [];
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [
        { job_id: "job-both", clears_air: true, state: "unknown", confirm_token: "stop", target: "192.0.2.10:23" },
      ],
      airOff: [
        { job_id: "job-both", target: "NETWORK:192.0.2.10", confirm_token: "stop", manual_air_off_hint: "连接中断，请手动关闭气泵" },
        { job_id: "air-other", target: "192.0.2.11:23", confirm_token: "air-other", manual_air_off_hint: "书房机请手动关闭气泵" },
      ],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath === "/api/jobs/stop-targets") {
          return { jobs: state.jobs, manual_air_off_alerts: state.airOff, can_acknowledge_stop: true };
        }
        if (reqPath === "/api/jobs/acknowledge-stop") {
          ackCalls.push(body);
          const dropped = state.jobs.find((j) => j.job_id === body.job_id) || null;
          state.jobs = state.jobs.filter((j) => j.job_id !== body.job_id);
          const canon = (t) => String(t || "").trim().toLowerCase().replace(/^network:/, "").replace(/^(?!.*:)(.+)$/, "$1:23");
          const airBefore = state.airOff.length;
          state.airOff = state.airOff.filter(
            (a) => a.job_id !== body.job_id && !(dropped && canon(dropped.target) === canon(a.target)),
          );
          return { acknowledged: true, air_off_acknowledged: state.airOff.length !== airBefore };
        }
        return null;
      },
    });
    try {
      await open("/");
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });

      // (1) 同 jobId 合一：总条目为 2（job-both 合一 + 书房机 air-other），不是 3 条
      assert.equal(await bar.getAttribute("data-emergency-count"), "2", "同 jobId 两类提醒必须合为 1 条");
      assert.match(await bar.innerText(), /停机结果未确认，且请手动关闭气泵/);
      assert.match(await bar.innerText(), /激光已熄灭.*激光头已停稳.*气泵已手动关闭/);
      assert.equal((await page.getByTestId("emergency-primary-action").innerText()).trim(), "已确认停稳并关气泵");

      await page.getByTestId("emergency-primary-action").click();
      const dlg1 = page.getByTestId("app-dialog");
      await dlg1.waitFor();
      const dlg1Text = await dlg1.innerText();
      assert.match(dlg1Text, /客厅雕刻机（192\.0\.2\.10:23）/, "确认框必须写清目标机器名与地址");
      assert.match(dlg1Text, /激光已熄灭/);
      assert.match(dlg1Text, /激光头已完全停稳/);
      assert.match(dlg1Text, /气泵已手动关闭/);
      // 默认焦点必须在取消按钮
      await page.waitForFunction(
        () => document.activeElement?.getAttribute("data-dialog-action") === "cancel",
        null,
        { timeout: 3_000 },
      );
      await dlg1.locator('[data-dialog-action="confirm"]').click();
      await dlg1.waitFor({ state: "detached" });

      assert.deepEqual(ackCalls.at(-1), { job_id: "job-both", confirmed: true, confirm_token: "stop" });
      // 只清了 job-both，书房机 air-other 仍留在红条里
      await bar.filter({ hasText: "书房雕刻机（192.0.2.11:23）" }).waitFor({ timeout: 5_000 });
      assert.equal(await bar.getAttribute("data-emergency-count"), "1");

      // (2) 不同 jobId、同一台机器（含前缀/大小写差异）+ 另一台机器 air-other：
      st.recent = [];
      st.jobs = [{ job_id: "halt-same-m", clears_air: true, state: "unknown", confirm_token: "stop", target: "NETWORK:192.0.2.10" }];
      st.airOff = [
        { job_id: "air-same-m", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "客厅机请关气泵" },
        { job_id: "air-other", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机请关气泵" },
      ];
      await wake(page);
      await page.locator('#emergency-alert-bar[data-emergency-count="3"]').waitFor({ timeout: 5_000 });
      assert.equal(await bar.getAttribute("data-emergency-count"), "3");

      // (2a) 展开列表先只点同机的 air-same-m：确认框显示目标机器且只问气泵、不提停稳，确认后 halt-same-m 与 air-other 必须留在红条
      await page.getByTestId("emergency-more-toggle").click();
      const airSameBtn = bar.locator('button[data-alert-id="air-off:air-same-m"]');
      await airSameBtn.waitFor({ state: "visible" });
      await airSameBtn.click();
      const dlg3a = page.getByTestId("app-dialog");
      await dlg3a.waitFor();
      const dlg3aText = await dlg3a.innerText();
      assert.match(dlg3aText, /客厅雕刻机（192\.0\.2\.10:23）/);
      assert.match(dlg3aText, /气泵/);
      assert.doesNotMatch(dlg3aText, /激光已熄灭/, "异 jobId 只确认气泵时不得宣称清除停稳");
      await dlg3a.locator('[data-dialog-action="confirm"]').click();
      await dlg3a.waitFor({ state: "detached" });
      assert.deepEqual(ackCalls.at(-1), { job_id: "air-same-m", confirmed: true, confirm_token: "air" });
      await page.waitForFunction(
        () => document.getElementById("emergency-alert-bar")?.getAttribute("data-emergency-count") === "2",
        null,
        { timeout: 5_000 },
      );
      assert.match(await bar.innerText(), /停机结果未确认/, "异 jobId 只确认气泵后，同机停机未确认必须留着");

      // (2b) 恢复同机异编号气泵 air-same-m-2，现在点 halt-same-m 的「已确认停稳」：确认框写明含气泵，确认后同机两条都清、书房机 air-other 仍留着
      st.airOff = [
        { job_id: "air-same-m-2", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "客厅机请关气泵" },
        { job_id: "air-other", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机请关气泵" },
      ];
      await wake(page);
      await page.waitForFunction(
        () => document.getElementById("emergency-alert-bar")?.getAttribute("data-emergency-count") === "3",
        null,
        { timeout: 5_000 },
      );
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );
      assert.equal((await page.getByTestId("emergency-primary-action").innerText()).trim(), "已确认停稳");
      await page.getByTestId("emergency-primary-action").click();
      const dlg3b = page.getByTestId("app-dialog");
      await dlg3b.waitFor();
      const dlg3bText = await dlg3b.innerText();
      assert.match(dlg3bText, /激光已熄灭/);
      assert.match(dlg3bText, /气泵已手动关闭/);
      await dlg3b.locator('[data-dialog-action="confirm"]').click();
      await dlg3b.waitFor({ state: "detached" });
      assert.deepEqual(ackCalls.at(-1), { job_id: "halt-same-m", confirmed: true, confirm_token: "stop" });
      await bar.filter({ hasText: "书房雕刻机（192.0.2.11:23）" }).waitFor({ timeout: 5_000 });
      assert.equal(await bar.getAttribute("data-emergency-count"), "1", "确认客厅机停稳只清客厅机停稳与气泵，书房机不受影响");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // =========================================================================
  // 5. 独立审查 #1/#3/#4/#5/#6/#7/#8 + 真实点击急停验证（1440 & 390）：
  //    - #1 弹窗期间状态变化拦截提交并就地提示“状态刚变了，请重新核对”；
  //    - #3 普通确认框已打开时点红条，紧急确认立刻插队、结束后原确认框返回且安全勾选复位；
  //    - #4 次条失败自动重新展开并可见；
  //    - #5 下拉（Picker）打开时鼠标/键盘点红条立即收起下拉且确认框 elementFromPoint 直达；焦点在展开红条列表按 Esc 只收列表不关背后弹层；
  //    - #6 任务面板避让红条（1440 & 390）且每台机器停止/急停按钮 elementFromPoint 直达；
  //    - #7 同任务新增气泵危险触发读屏重播与 650ms 防连点；
  //    - #8 解除报警确认后真实发出恰好一次 unlock 请求；
  //    - 红条在场时真实点击急停，恰好发出一次急停请求，红条零额外请求。
  // =========================================================================
  {
    const ackCalls = [];
    const safeActions = [];
    let failSecondJobId = "";
    let pendingAir;
    let rejectUnlock;

    let textGenSeq = 0;
    let sentWfId = "";
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [{ job_id: "halt-stale", state: "unknown", confirm_token: "stop", target: "192.0.2.10:23" }],
      airOff: [],
      handler(reqPath, body, state) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        if (reqPath === "/api/text-task/generate") {
          textGenSeq += 1;
          return state.workflow(`wf-text-s5-${textGenSeq}`);
        }
        if (reqPath === "/api/jobs/stop-targets") {
          return { jobs: state.jobs, manual_air_off_alerts: state.airOff, can_acknowledge_stop: true };
        }
        if (reqPath === "/api/jobs/acknowledge-stop") {
          ackCalls.push(body);
          if (body.job_id === "air-dock-1") {
            return pendingAir.then(() => {
              state.airOff = [];
              return { acknowledged: true, air_off_acknowledged: true };
            });
          }
          if (body.job_id === "halt-stale" && body.confirm_token !== state.jobs[0].confirm_token) {
            return { httpStatus: 409, body: { success: false, detail: { error_code: "state_changed" } } };
          }
          if (failSecondJobId && body.job_id === failSecondJobId) {
            return { httpStatus: 500, body: { success: false, result: "书房机通信失败" } };
          }
          state.jobs = state.jobs.filter((j) => j.job_id !== body.job_id);
          state.airOff = state.airOff.filter((a) => a.job_id !== body.job_id);
          return { acknowledged: true, air_off_acknowledged: true };
        }
        if (reqPath === "/api/workflow" && body.action === "cancel" && body.workflow_id === "wf-r2") {
          return { httpStatus: 503, body: { success: false, result: "书房机断线" } };
        }
        if (reqPath === "/api/workflow" && body.action === "confirm_send") {
          sentWfId = body.workflow_id;
          return state.workflow(body.workflow_id, {
            status: "completed",
            send_result: { running: false, target: "192.0.2.10:23", lines_sent: 100, total_lines: 100 },
          });
        }
        if (reqPath === "/api/workflow" && body.action === "status" && body.workflow_id && body.workflow_id === sentWfId) {
          return state.workflow(body.workflow_id, {
            status: "completed",
            send_result: { running: false, target: "192.0.2.10:23", lines_sent: 100, total_lines: 100 },
          });
        }
        if (reqPath === "/api/safe-action") {
          safeActions.push(body);
          if (body.action === "unlock") {
            if (rejectUnlock?.pending) {
              state.live = { ...state.live, state: "Run", raw: "<Run>", busy: true };
              return rejectUnlock.pending.promise;
            }
            state.live = { state: "Idle", raw: "<Idle>", target_key: "network:192.0.2.10:23" };
            if (rejectUnlock) return rejectUnlock;
            return { ok: true, message: "已解锁" };
          }
          if (body.action === "emergency_stop") {
            return { ok: true, message: "急停 0x18 已写出" };
          }
        }
        return null;
      },
    });
    try {
      await open("/");
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });

      // (#7) 同任务新增气泵危险 → 读屏播报更新且按钮进入 650ms 防连点保护
      const liveBeforeUpgrade = await page.getByTestId("emergency-alert-live").textContent();
      Object.assign(st.jobs[0], { confirm_token: "both", clears_air: true });
      st.airOff = [{ job_id: "halt-stale", target: "192.0.2.10:23", confirm_token: "both", manual_air_off_hint: "请手动关闭气泵" }];
      await wake(page);
      await bar.filter({ hasText: "已确认停稳并关气泵" }).waitFor({ timeout: 5_000 });
      const liveAfterUpgrade = await page.getByTestId("emergency-alert-live").textContent();
      assert.notEqual(liveAfterUpgrade, liveBeforeUpgrade, "同任务新增气泵危险必须重新播报");
      assert.match(liveAfterUpgrade || "", /气泵/);
      assert.equal(
        await page.getByTestId("emergency-primary-action").getAttribute("data-swap-guard"),
        "true",
        "同任务升级为合并确认时必须触发防连点保护",
      );
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );

      // (#1) 确认框打开期间状态变化（撤掉气泵只留停稳）→ 提交原凭证后由后端拒绝并就地提示“状态刚变了，请重新核对”
      const acksBeforeStale = ackCalls.length;
      await page.getByTestId("emergency-primary-action").click();
      const staleDlg = page.getByTestId("app-dialog");
      await staleDlg.waitFor();
      st.airOff = [];
      Object.assign(st.jobs[0], { confirm_token: "new-stop", clears_air: false });
      await staleDlg.locator('[data-dialog-action="confirm"]').click();
      await staleDlg.waitFor({ state: "detached" });
      await page.getByTestId("emergency-alert-error").filter({ hasText: "状态刚变了，请重新核对" }).waitFor({ timeout: 5_000 });

      assert.equal(ackCalls.length, acksBeforeStale + 1);
      assert.equal(ackCalls.at(-1).confirm_token, "both", "只提交打开弹窗时的凭证");
      await bar.filter({ hasText: "已确认停稳" }).waitFor();
      assert.equal(await staleDlg.count(), 0);

      // (#4) 次条失败时自动重新展开并可见
      st.jobs = [{ job_id: "halt-stale", state: "unknown", confirm_token: "stop", target: "192.0.2.10:23" }];
      st.airOff = [{ job_id: "air-fail-2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" }];
      failSecondJobId = "air-fail-2";
      await wake(page);
      await page.getByTestId("emergency-more-toggle").click();
      await bar.locator('button[data-alert-id="air-off:air-fail-2"]').click();
      const failDlg = page.getByTestId("app-dialog");
      await failDlg.waitFor();
      await failDlg.locator('[data-dialog-action="confirm"]').click();
      await failDlg.waitFor({ state: "detached" });
      // 列表自动重新展开，次条错误直接可见
      await page.getByTestId("emergency-alert-list").waitFor({ state: "visible", timeout: 5_000 });
      await page.getByTestId("emergency-alert-list").getByTestId("emergency-alert-error").filter({ hasText: "书房机通信失败" }).waitFor({ timeout: 5_000 });
      failSecondJobId = "";

      // (#3) 普通确认框（含真实 repeat-send 必勾选框）已打开并勾选后点红条 → 紧急确认立刻插队，关闭后原确认框回来且安全勾选必须复位为未勾选
      await page.getByTestId("emergency-more-toggle").click();
      // 清掉客厅机未停稳任务（保留书房机气泵红条），使客厅机允许开刻并触发真实重复发送 requireCheck 勾选框
      st.jobs = [];
      st.airOff = [{ job_id: "air-fail-2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" }];
      await wake(page);
      await bar.filter({ hasText: "书房雕刻机（192.0.2.11:23）" }).waitFor({ timeout: 5_000 });
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );

      // 第一次发送完成以记下本次刀路 SHA-256
      await page.getByTestId("home-make-text").click();
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor({ timeout: 10_000 });
      await page.getByTestId("make-primary-btn").click();
      const firstSendDlg = page.getByTestId("app-dialog");
      await firstSendDlg.filter({ hasText: "开始雕刻" }).waitFor();
      await firstSendDlg.locator('[data-dialog-action="confirm"]').click();
      await firstSendDlg.waitFor({ state: "detached" });
      await page.locator("#send-overlay").waitFor({ state: "visible", timeout: 10_000 }).catch(() => {});
      const closeOverlay = page.locator("#send-overlay button", { hasText: /关闭|收起/ }).first();
      if (await closeOverlay.count()) await closeOverlay.click();
      const minDock = page.locator("#job-progress-minimize");
      if (await minDock.count()) await minDock.click();

      // 第二次开刻（改文字重新生成同 SHA-256 的新预览）：弹出带 requireCheck 勾选框的重复发送确认框
      await page.getByTestId("home-make-text").click();
      await page.getByTestId("make-text-input").fill("李四");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor({ timeout: 10_000 });
      await page.getByTestId("make-primary-btn").click();
      const makeDlg = page.getByTestId("app-dialog");
      await makeDlg.filter({ hasText: "刚刻过" }).waitFor({ timeout: 5_000 });
      const repeatCheck = makeDlg.getByRole("checkbox");
      await repeatCheck.waitFor({ state: "visible" });
      assert.equal(await makeDlg.locator('[data-dialog-action="confirm"]').isDisabled(), true, "未勾选换料前确认按钮必须禁用");
      await repeatCheck.check();
      assert.equal(await makeDlg.locator('[data-dialog-action="confirm"]').isEnabled(), true);

      // 此时点顶部红条：紧急确认立刻插队到重复发送确认框前面
      await page.getByTestId("emergency-primary-action").click();
      await makeDlg.filter({ hasText: "确认已关闭气泵" }).waitFor({ timeout: 5_000 });
      await makeDlg.locator('[data-dialog-action="cancel"]').click();

      // 紧急确认结束后，原重复发送确认框回来，且必勾选框必须已复位为未勾选
      await makeDlg.filter({ hasText: "刚刻过" }).waitFor({ timeout: 5_000 });
      assert.equal(await repeatCheck.isChecked(), false, "紧急确认插队返回后原确认框安全勾选必须复位为未勾选");
      assert.equal(await makeDlg.locator('[data-dialog-action="confirm"]').isDisabled(), true);
      await makeDlg.locator('[data-dialog-action="cancel"]').click();
      await makeDlg.waitFor({ state: "detached" });
      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // 恢复双条状态供后续 #5 Picker 与展开列表 Esc 测试
      st.jobs = [{ job_id: "halt-stale", state: "unknown", confirm_token: "stop", target: "192.0.2.10:23" }];
      st.airOff = [{ job_id: "air-fail-2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" }];
      await wake(page);
      await page.waitForFunction(
        () => document.getElementById("emergency-alert-bar")?.getAttribute("data-emergency-count") === "2",
        null,
        { timeout: 5_000 },
      );
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );

      // (#5 桌面 1440) 双条气泵提醒下打开连接弹窗里的 PickerSelect（#conn-baudrate）：
      // 鼠标/键盘触发红条立即收起下拉，确认框按钮 elementFromPoint 直达；焦点在展开红条列表按 Esc 只收列表不关弹窗
      st.jobs = [];
      st.airOff = [
        { job_id: "air-p1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "客厅机气泵未关" },
        { job_id: "air-p2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" },
      ];
      await wake(page);
      await page.waitForFunction(
        () => document.getElementById("emergency-alert-bar")?.getAttribute("data-emergency-count") === "2",
        null,
        { timeout: 5_000 },
      );
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );
      await page.locator("#nav-hardware-status").click();
      const connModal = page.locator("#device-connection-modal");
      await connModal.waitFor({ state: "visible", timeout: 5_000 });
      await page.locator("#conn-channel-serial").click();
      await page.locator("#conn-baudrate").click();
      const picker = page.getByTestId("conn-baudrate-picker");
      await picker.waitFor({ state: "visible", timeout: 5_000 });

      // 鼠标点红条按钮 → Picker 立即收起，确认框在顶层且取消按钮真实可命中
      await page.getByTestId("emergency-primary-action").click();
      await picker.waitFor({ state: "detached", timeout: 5_000 });
      const dlgOverPicker = page.getByTestId("app-dialog");
      await dlgOverPicker.waitFor({ state: "visible", timeout: 5_000 });
      const dlgHitOk = await dlgOverPicker.locator('[data-dialog-action="cancel"]').evaluate((el) => {
        const r = el.getBoundingClientRect();
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        return Boolean(top && el.contains(top));
      });
      assert.equal(dlgHitOk, true, "1440：Picker 收起后确认框按钮必须直接可点，不得被 .m-veil 压住");
      await dlgOverPicker.locator('[data-dialog-action="cancel"]').click();
      await dlgOverPicker.waitFor({ state: "detached" });

      // 键盘路径：重新打开 Picker，Tab 移到红条按钮并按 Enter → Picker 同样立即收起，确认框直接可点
      // 只延迟 Picker 的初始聚焦，直到真实 Tab 到达红条。保留 16 次上限。
      await page.evaluate(() => {
        const schedule = window.setTimeout;
        window.setTimeout = function (callback, delay, ...args) {
          if (delay === 0 && new Error().stack?.includes("/Picker.jsx")) {
            window.runPickerFocus = () => {
              window.setTimeout = schedule;
              callback(...args);
            };
            return 0;
          }
          return schedule.call(window, callback, delay, ...args);
        };
      });
      await page.locator("#conn-baudrate").click();
      await picker.waitFor({ state: "visible", timeout: 5_000 });
      let reachedPrimary = false;
      for (let i = 0; i < 16; i += 1) {
        await page.keyboard.press("Tab");
        const isPrimary = await page.evaluate(
          () => document.activeElement?.getAttribute("data-testid") === "emergency-primary-action",
        );
        if (isPrimary) {
          reachedPrimary = true;
          break;
        }
      }
      assert.equal(reachedPrimary, true, "1440：打开 Picker 时键盘 Tab 必须能到达红条主按钮");
      const focus = await page.evaluate(() => {
        const primary = document.querySelector('[data-testid="emergency-primary-action"]');
        const before = document.activeElement === primary;
        window.runPickerFocus();
        return { before, disabled: primary.disabled, guard: primary.dataset.swapGuard,
          after: document.activeElement.getAttribute("data-testid") || document.activeElement.getAttribute("role") };
      });
      assert.equal(focus.after, "emergency-primary-action", JSON.stringify(focus));
      await page.keyboard.press("Enter");
      await picker.waitFor({ state: "detached", timeout: 5_000 });
      await dlgOverPicker.waitFor({ state: "visible", timeout: 5_000 });
      await dlgOverPicker.locator('[data-dialog-action="cancel"]').click();
      await dlgOverPicker.waitFor({ state: "detached" });

      // 展开红条列表并聚焦其中按钮，按 Esc 只收起红条列表，连接弹窗仍打开
      await page.getByTestId("emergency-more-toggle").click();
      const listBtn = page.getByTestId("emergency-alert-list").locator("button").first();
      await listBtn.focus();
      await page.keyboard.press("Escape");
      await page.getByTestId("emergency-alert-list").waitFor({ state: "detached", timeout: 5_000 });
      assert.equal(await connModal.isVisible(), true, "1440：焦点在展开红条列表按 Esc 不得关掉背后弹窗");

      await page.locator("#conn-channel-network").click();
      await page.locator("#device-conn-close").click();
      await connModal.waitFor({ state: "detached" });
      if (await page.locator("#job-progress-minimize").count()) {
        await page.locator("#job-progress-minimize").click();
        await page.locator("#job-progress-dock").waitFor({ state: "detached" });
      }

      // (#8) 解除报警：无运行任务时点击“解除报警”并确认 → 恰好发出一次 unlock 请求
      st.jobs = [];
      st.airOff = [];
      st.live = { state: "Alarm", unlock_token: "alarm", raw: "<Alarm>", non_idle: true, target_key: "network:192.0.2.10:23" };
      await wake(page);
      await bar.filter({ hasText: "雕刻机报警了" }).waitFor({ timeout: 5_000 });
      await page.waitForFunction(
        () => document.querySelector('[data-testid="emergency-primary-action"]')?.getAttribute("data-swap-guard") !== "true",
        null,
        { timeout: 3_000 },
      );
      const unlocksBefore = safeActions.filter((a) => a.action === "unlock").length;
      await page.getByTestId("emergency-primary-action").click();
      const unlockDlg = page.getByTestId("app-dialog");
      await unlockDlg.waitFor();
      assert.match(await unlockDlg.innerText(), /客厅雕刻机（192\.0\.2\.10:23）/, "解除报警确认框必须标明机器");
      await unlockDlg.locator('[data-dialog-action="confirm"]').click();
      await unlockDlg.waitFor({ state: "detached" });
      await bar.waitFor({ state: "detached" });
      assert.equal(safeActions.find((a) => a.action === "unlock").unlock_token, "alarm");
      assert.equal(
        safeActions.filter((a) => a.action === "unlock").length,
        unlocksBefore + 1,
        "允许解除时确认后必须恰好发出 1 次 unlock 请求",
      );

      // 正常响应顺序：立即返回 409，不等待红条消失。随后模拟解锁在途时巡检先读到 Run。
      const notice = page.getByTestId("unlock-notice");
      const alarm = { state: "Alarm", unlock_token: "again", raw: "<Alarm>", non_idle: true, target_key: "network:192.0.2.10:23" };
      const refusal = (httpStatus, result) => ({
        httpStatus, body: { success: false, result, detail: httpStatus === 409 ? { error_code: "state_changed" } : null },
      });
      const startUnlock = async () => {
        st.live = alarm;
        await wake(page);
        await page.getByTestId("emergency-primary-action").click();
        await unlockDlg.waitFor();
        assert.equal(await notice.count(), 0, "再次解除时清除旧提示");
        await unlockDlg.locator('[data-dialog-action="confirm"]').click();
      };
      const checkNotice = async (reason) => {
        await notice.waitFor({ state: "visible", timeout: 3000 });
        const text = await notice.innerText();
        assert.ok(text.includes("刚才的解锁") && text.includes(reason), text);
        assert.match(text, /客厅雕刻机（192\.0\.2\.10:23）/);
        assert.equal(await unlockDlg.count(), 0);
        assert.equal(await page.getByText(reason, { exact: false }).count(), 1);
        assert.equal(await bar.getByText(reason, { exact: false }).count(), 0);
        assert.equal(await notice.evaluate((el) => {
          const r = el.getBoundingClientRect();
          return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2))
            && Boolean(el.closest('[role="status"]')) && !el.parentElement.closest('[aria-live]');
        }), true, "短提示在遮罩上可见，且只有一个播报区");
      };
      rejectUnlock = refusal(409, "机器当前没有报警，未发送解锁指令");
      await startUnlock();
      await bar.waitFor({ state: "detached" });
      await checkNotice("机器当前没有报警");
      assert.equal(safeActions.filter((a) => a.action === "unlock").length, unlocksBefore + 2);

      for (const [status, reason] of [
        [409, "机器刚刚又报了警，请重新核对"],
        [400, "握手失败"],
        [0, "刚才的解锁不知道有没有执行，请到机器旁确认"],
      ]) {
        const pending = {};
        pending.promise = new Promise((resolve) => { pending.resolve = resolve; });
        rejectUnlock = { pending };
        if (!status) {
          // 只接管真实请求的 25 秒超时回调，在 Run 已显示后手动触发。
          await page.evaluate(() => {
            const schedule = window.setTimeout;
            window.setTimeout = function (callback, delay, ...args) {
              if (delay === 25000) {
                window.setTimeout = schedule;
                window.expireUnlock = () => callback(...args);
                return 0;
              }
              return schedule.call(window, callback, delay, ...args);
            };
          });
        }
        await startUnlock();
        await wake(page);
        await bar.waitFor({ state: "detached" });
        assert.equal(st.live.state, "Run");
        st.live = alarm;
        if (!status) await page.evaluate(() => window.expireUnlock());
        else rejectUnlock.pending.resolve(refusal(status, reason));
        await wake(page);
        await bar.waitFor({ state: "visible" });
        await checkNotice(reason);
        if (!status) rejectUnlock.pending.resolve(refusal(409, "迟到的返回"));
        await assertBarHitTestable(page, reason);
        await assertEstopReachable(page, reason);
        if (status === 400) {
          await page.getByTestId("top-search-btn").click();
          const search = page.getByTestId("global-search-modal");
          await search.waitFor();
          await checkNotice(reason);
          await assertBarHitTestable(page, reason);
          await assertEstopReachable(page, reason);
          await page.keyboard.press("Escape");
          await search.waitFor({ state: "detached" });
        }
      }
      assert.equal(safeActions.filter((a) => a.action === "unlock").length, unlocksBefore + 5);
      rejectUnlock = null;
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor();
      await checkNotice("刚才的解锁不知道有没有执行");
      await assertBarHitTestable(page, "解锁提示和任务面板");
      await assertEstopReachable(page, "解锁提示和任务面板");
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });

      // (#6 桌面 1440) 任务面板避让红条：两台运行任务 + 气泵红条，面板顶边不压红条，每台停止与急停 elementFromPoint 直达
      st.live = { state: "Idle", raw: "<Idle>", target_key: "network:192.0.2.10:23" };
      st.airOff = [{ job_id: "air-dock-1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "请手动关闭气泵" }];
      st.jobs = [
        { job_id: "run-1", workflow_id: "wf-r1", state: "running", phase: "streaming", mode: "network", target: "192.0.2.10:23", lines_sent: 20, total_lines: 100, elapsed_ms: 5_000 },
        { job_id: "run-2", workflow_id: "wf-r2", state: "running", phase: "streaming", mode: "network", target: "192.0.2.11:23", lines_sent: 40, total_lines: 100, elapsed_ms: 8_000 },
      ];
      await wake(page);
      await bar.waitFor({ state: "visible", timeout: 5_000 });
      await page.locator("#job-progress-dock").waitFor({ state: "visible", timeout: 5_000 });
      await page.waitForTimeout(250);
      await assertEstopReachable(page, "任务面板+红条 1440");
      const deskDockCheck = await page.evaluate(() => {
        const head = document.getElementById("emergency-alert-bar-head")?.getBoundingClientRect();
        const dock = document.getElementById("job-progress-dock")?.getBoundingClientRect();
        const ids = ["job-progress-cancel-0", "job-progress-cancel-1", "job-progress-estop-0", "job-progress-estop-1"];
        const hits = {};
        for (const id of ids) {
          const el = document.getElementById(id);
          el?.scrollIntoView?.({ block: "nearest" });
          const r = el?.getBoundingClientRect();
          const top = r && r.width > 0 ? document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) : null;
          hits[id] = Boolean(top && el.contains(top));
        }
        return { headBottom: head?.bottom ?? 0, dockTop: dock?.top ?? 0, hits };
      });
      assert.ok(
        deskDockCheck.dockTop >= deskDockCheck.headBottom + 6,
        `1440：任务面板顶边(${deskDockCheck.dockTop})必须低于红条底边(${deskDockCheck.headBottom})`,
      );
      for (const [id, ok] of Object.entries(deskDockCheck.hits)) {
        assert.equal(ok, true, `1440：任务面板内 ${id} 必须直接可点`);
      }

      // A 机确认挂起时，B 机仍能操作。A 成功后保留 B 的取消失败原因。
      let releaseAir;
      pendingAir = new Promise((resolve) => { releaseAir = resolve; });
      await page.getByTestId("emergency-primary-action").click();
      const pendingStarted = page.waitForRequest((req) => req.url().endsWith("/api/jobs/acknowledge-stop"));
      await page.locator('[data-dialog-action="confirm"]').click();
      await pendingStarted;
      assert.ok(await page.locator("#job-progress-estop-1").isEnabled());
      await page.locator("#job-progress-cancel-1").click();
      await page.locator('[data-dialog-action="confirm"]').click();
      const failure = page.locator("#job-progress-note").filter({ hasText: "取消失败：书房机断线" });
      await failure.waitFor();
      st.jobs[1] = { ...st.jobs[1], job_id: "framing-b", workflow_id: "framing-b" };
      await wake(page);
      // jobsView 按任务编号排序，换成走边框任务后 B 机的行号会变。
      const frameB = page.locator('section[title="任务标识：framing-b"]');
      await frameB.getByRole("button", { name: "暂停" }).waitFor();
      assert.ok(await frameB.getByRole("button", { name: "暂停" }).isEnabled());
      assert.ok(await frameB.getByRole("button", { name: "停止走边框" }).isEnabled());
      releaseAir();
      await bar.waitFor({ state: "detached" });
      assert.ok(await failure.isVisible());
      st.airOff = [{ job_id: "air-estop", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "请手动关闭气泵" }];
      await wake(page);
      await bar.waitFor();
      // 红条在场时真实点击急停：恰好发出 1 次急停请求，红条零额外确认请求
      await page.locator("#job-progress-minimize").click();
      await page.locator("#job-progress-dock").waitFor({ state: "detached" });
      const acksBeforeEstop = ackCalls.length;
      const estopsBefore = safeActions.filter((a) => a.action === "emergency_stop").length;
      await page.locator("#nav-estop").click();
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor({ timeout: 5_000 });
      assert.equal(
        safeActions.filter((a) => a.action === "emergency_stop").length,
        estopsBefore + 1,
        "红条在场按急停必须恰好发 1 次急停请求",
      );
      assert.equal(ackCalls.length, acksBeforeEstop, "按急停时红条不得发出额外确认请求");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // =========================================================================
  // 6. 真实触屏手机 390×844（html.is-phone）专项验证 #5 Picker 收起与 #6 任务面板避让红条
  // =========================================================================
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: PHONES.portrait,
      theme: "light",
      touch: true,
      jobs: [],
      airOff: [
        { job_id: "air-m-390-1", target: "192.0.2.10:23", confirm_token: "air", manual_air_off_hint: "客厅机气泵未关" },
        { job_id: "air-m-390-2", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" },
      ],
      handler(reqPath) {
        if (reqPath === "/api/machines") return { machines: MACHINES };
        return null;
      },
    });
    try {
      await open("/");
      const bar = page.locator("#emergency-alert-bar");
      await bar.waitFor({ state: "visible", timeout: 10_000 });
      assert.equal(await page.evaluate(() => document.documentElement.classList.contains("is-phone")), true);

      // (#5 手机 390) 打开开刻弹层里的材料 Picker（.m-veil z-index 9999）→ 点红条按钮立即收起 Picker 且确认框直达可点
      await page.getByTestId("home-make-text").click();
      await page.getByTestId("make-sheet").waitFor({ state: "visible", timeout: 5_000 });
      await page.getByTestId("make-row-material").click();
      const picker390 = page.locator(".m-veil .m-pop");
      await picker390.waitFor({ state: "visible", timeout: 5_000 });

      await page.getByTestId("emergency-primary-action").click();
      await picker390.waitFor({ state: "detached", timeout: 5_000 });
      const dlg390 = page.getByTestId("app-dialog");
      await dlg390.waitFor({ state: "visible", timeout: 5_000 });
      const hit390 = await dlg390.locator('[data-dialog-action="cancel"]').evaluate((el) => {
        const r = el.getBoundingClientRect();
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        return Boolean(top && el.contains(top));
      });
      assert.equal(hit390, true, "390：Picker 收起后确认框按钮必须直接可点");
      await dlg390.locator('[data-dialog-action="cancel"]').click();
      await dlg390.waitFor({ state: "detached" });

      await page.keyboard.press("Escape");
      await page.getByTestId("make-sheet").waitFor({ state: "detached" });

      // (#6 手机 390) 两台运行任务 + 气泵红条：任务面板顶边严格低于红条底边，每台停止/急停均可命中
      st.jobs = [
        { job_id: "run-p1", workflow_id: "wf-p1", state: "running", phase: "streaming", mode: "network", target: "192.0.2.10:23", lines_sent: 20, total_lines: 100, elapsed_ms: 5_000 },
        { job_id: "run-p2", workflow_id: "wf-p2", state: "running", phase: "streaming", mode: "network", target: "192.0.2.11:23", lines_sent: 40, total_lines: 100, elapsed_ms: 8_000 },
      ];
      st.airOff = [{ job_id: "air-m-390", target: "192.0.2.11:23", confirm_token: "air", manual_air_off_hint: "书房机气泵未关" }];
      await wake(page);
      await page.locator("#job-progress-dock").waitFor({ state: "visible", timeout: 5_000 });
      await page.waitForTimeout(250);
      await assertEstopReachable(page, "任务面板+红条 390");
      const phoneDockCheck = await page.evaluate(() => {
        const head = document.getElementById("emergency-alert-bar-head")?.getBoundingClientRect();
        const dock = document.getElementById("job-progress-dock")?.getBoundingClientRect();
        const ids = ["job-progress-cancel-0", "job-progress-cancel-1", "job-progress-estop-0", "job-progress-estop-1"];
        const hits = {};
        for (const id of ids) {
          const el = document.getElementById(id);
          el?.scrollIntoView?.({ block: "nearest" });
          const r = el?.getBoundingClientRect();
          const top = r && r.width > 0 ? document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) : null;
          hits[id] = Boolean(top && el.contains(top));
        }
        return { headBottom: head?.bottom ?? 0, dockTop: dock?.top ?? 0, hits };
      });
      assert.ok(
        phoneDockCheck.dockTop >= phoneDockCheck.headBottom + 6,
        `390：任务面板顶边(${phoneDockCheck.dockTop})必须低于红条底边(${phoneDockCheck.headBottom})`,
      );
      for (const [id, ok] of Object.entries(phoneDockCheck.hits)) {
        assert.equal(ok, true, `390：任务面板内 ${id} 必须直接可点`);
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  console.log("EMERGENCY_BAR_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
