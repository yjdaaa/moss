// 整站接线贯通浏览器测试（版本三）：
// 1. 首页 → 写字 → 开刻 → 收起 → 再准备一张照片 → 急停（含本地草稿键不覆盖旧工作台）；
// 2. 首页 → 接着刻（单轨续刻，第 40 行确认框、默认焦点取消、完成后结清）+ 首页“刻好了”横条点“刚刚好”不说假话；
// 3. 材料 → 详情（刷新驻留与逐层返回）→ 试刻 → 收起切页仍跟踪 → 停止（360px 窄屏完整可点）→ 让它刻得更准；
// 4. 最近刻过/草稿/从头刻回填不重发、立体看看开 TwinSheet、先连接雕刻机开连接弹窗、移动激光头去 /device/laser、SVG 转画板零上传；
// 5. 设置 MOSS_WIRED_SHOT_DIR 时输出电脑 & 手机 × 浅色 & 深色全套集成截图。
// Run: node tests/wired-flow.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { PHONES, estopReply, openApp, openAppEnv } from "./_appFixture.mjs";
import { trackApiRequests, waitUntil } from "./_harness.mjs";

const shotDir = process.env.MOSS_WIRED_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const TINY_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);
const SIMPLE_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20" width="40mm" height="20mm"><rect x="2" y="2" width="36" height="16" fill="none" stroke="#000"/></svg>';

const deviceConnected = (page) => page.getByText(/雕刻机已连接|正在雕刻/).first().waitFor({ timeout: 8_000 });
const estopButton = (page) => page.locator("#nav-estop, #app-dialog-estop").last();
const isEstop = ({ path: p, body }) => p === "/api/safe-action" && body.action === "emergency_stop";

async function snap(page, filename) {
  if (!shotDir) return;
  await page.waitForTimeout(160);
  await page.screenshot({ path: path.join(shotDir, filename), animations: "disabled" });
}

const env = await openAppEnv();
try {
  // ========== 1. 首页 → 写字 → 开刻 → 收起 → 再准备一张照片 → 急停 ==========
  {
    let seq = 0;
    const uploads = [];
    const statusPolls = [];
    const app = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      handler: (p, body, st) => {
        if (p === "/api/upload/raw" || p === "/api/upload") {
          uploads.push(p);
          return { file_path: "uploads/photo-1.png", preview_url: "" };
        }
        if (p === "/api/text-task/generate") {
          seq += 1;
          return st.workflow(`wf-text-${seq}`, {
            draft: Boolean(body.draft),
            input: { text: body.text || "MOSS", material: body.material || "椴木", thickness_mm: body.thickness_mm || 3, origin: body.origin || "center" },
          });
        }
        if (p === "/api/workflow" && body.action === "preview") {
          seq += 1;
          return st.workflow(`wf-img-${seq}`, {
            source_type: body.source_type || "image",
            draft: Boolean(body.draft),
            input: body,
            artifacts: {
              ...st.workflow("tmp").artifacts,
              origin: body.origin || "center",
              engraving_mode: body.engraving_mode || "raster",
              scan_options: { overscan_mm: 2.5, overscan_auto: true },
            },
          });
        }
        if (p === "/api/workflow" && body.action === "confirm_send") {
          return {
            workflow_id: body.workflow_id,
            status: "sending",
            send_result: { running: true, target: "192.0.2.10:23", lines_sent: 8, total_lines: 100 },
          };
        }
        if (p === "/api/workflow" && body.action === "status") {
          statusPolls.push(body.workflow_id);
          return {
            ...st.workflow(body.workflow_id),
            status: "sending",
            send_result: { running: true, target: "192.0.2.10:23", lines_sent: 24, total_lines: 100 },
          };
        }
        return null;
      },
    });
    const { context, page, st, open } = app;
    const settled = trackApiRequests(page);
    try {
      await page.addInitScript(() => {
        localStorage.setItem("laser-forge-text", "旧工作台保留字");
      });
      await open("/");
      await deviceConnected(page);

      // 首页 → 写几个字（直接开 MakeSheet，不跳旧工作台）
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-sheet"][data-make-tool="text"]').waitFor();
      assert.equal(new URL(page.url()).search, "", "首页点写几个字不得跳转到旧工作台地址");

      await page.locator('[data-testid="make-text-input"]').fill("名牌A");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();

      // 核对本地草稿键隔离：新会话写 moss-make-v3-*，不覆盖旧工作台 laser-forge-text
      assert.equal(await page.evaluate(() => localStorage.getItem("moss-make-v3-text")), "名牌A");
      assert.equal(await page.evaluate(() => localStorage.getItem("laser-forge-text")), "旧工作台保留字", "新创作会话不得覆盖旧工作台本地草稿键");

      // 点“立体看看”打开 TwinSheet（叠在创作弹层之上），Esc 仅关立体看看
      await page.locator('[data-testid="make-open-twin"]').click();
      await page.locator('[data-testid="twin-sheet"]').waitFor();
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });
      assert.equal(await page.locator('[data-testid="make-sheet"]').isVisible(), true, "关掉立体看看后创作弹层应仍在");

      // 开刻确认（默认焦点取消，回车不发）→ 点确认开刻 → 弹层自动收起
      await page.locator('[data-testid="make-primary-btn"]:enabled').filter({ hasText: "开始雕刻" }).click();
      const dlg = page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      await page.waitForTimeout(80);
      await page.keyboard.press("Enter");
      await dlg.waitFor({ state: "detached" });
      await settled();
      assert.equal(st.posts.filter((p) => p.body?.action === "confirm_send").length, 0, "开刻确认默认焦点在取消，回车不得直接出光");

      await page.locator('[data-testid="make-primary-btn"]:enabled').filter({ hasText: "开始雕刻" }).click();
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      const sentJob = st.posts.find((p) => p.body?.action === "confirm_send");
      assert.ok(sentJob, "确认后应提交 confirm_send");

      // 收起后从首页点“刻张照片”直唤选文件准备下一件：带图打开弹层并出预览，此时上一件仍在刻，主按钮必须禁用
      // 从选照片起一直盯着：“开始雕刻”只要亮过一次就算失败，不只看最后一眼
      await page.evaluate(() => {
        window.__litStart = 0;
        const check = () => {
          const sheet = document.querySelector('[data-testid="make-sheet"]');
          const button = sheet?.querySelector('[data-testid="make-primary-btn"]');
          if (button && !button.disabled && button.textContent.includes("开始雕刻")) window.__litStart += 1;
        };
        new MutationObserver(check).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
        check();
      });
      const [snowChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.locator('[data-testid="home-make-image"]').click(),
      ]);
      await snowChooser.setFiles({
        name: "snow.png",
        mimeType: "image/png",
        buffer: TINY_PNG,
      });
      await page.locator('[data-testid="make-sheet"][data-make-tool="image"]').waitFor();
      // 弹层刚打开时预览还是上一件的“fresh”，不能拿它当准备好了；等按钮换成“正在雕刻…”
      const making = page.locator('[data-testid="make-primary-btn"]').filter({ hasText: "正在雕刻…" });
      await making.waitFor();
      assert.equal(await making.isDisabled(), true, "上一件正在刻时，新准备的照片主按钮必须禁用");
      await page.waitForFunction((title) => document.querySelector('[data-testid="make-sheet"]').innerText.includes(title), "snow.png");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(uploads.length, 1);
      assert.equal(await making.isDisabled(), true, "照片预览出来后主按钮仍须禁用");
      assert.equal(await page.evaluate(() => window.__litStart), 0, "从选照片起“开始雕刻”一次都不能亮");

      // 按急停：立发 emergency_stop 停到原设备并核对发给谁、提示是什么
      const estopBefore = st.posts.filter(isEstop).length;
      await estopButton(page).click();
      const estopDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: "已发送急停" });
      await estopDlg.waitFor({ timeout: 5_000 });
      const estopDlgText = await estopDlg.innerText();
      assert.match(estopDlgText, /急停 0x18 已写出|已发送/, `急停提示必须明确已发送: ${estopDlgText}`);
      assert.match(estopDlgText, /停止尚未确认|实体急停/, `急停提示必须提醒现场确认或实体急停: ${estopDlgText}`);
      assert.doesNotMatch(estopDlgText, /没有找到正在下发的任务|急停未确认/);
      const estops = st.posts.slice().filter(isEstop).slice(estopBefore);
      assert.ok(estops.length >= 1, "在刻准备照片期间按急停必须发出 emergency_stop");
      assert.ok(
        estops.every((e) => e.body.action === "emergency_stop" && e.body.confirmed === true),
        `急停载荷必须带 confirmed: true: ${JSON.stringify(estops)}`,
      );
      assert.ok(
        estops.every((e) => !e.body.host && !e.body.job_id),
        `停哪台由后端决定，界面不挑: ${JSON.stringify(estops)}`,
      );
      assert.ok(statusPolls.includes(sentJob.body.workflow_id), "收起弹层并切到照片后外壳仍应持续轮询任务 A");
      assert.deepEqual(st.errors, []);
      console.log("PASS 1/4: 首页→写字→立体看看→开刻收起→再准备照片→急停 + 草稿键隔离");
    } finally {
      await context.close();
    }
  }

  // ========== 2. 首页 → 接着刻（第 40 行单轨续刻）+ 首页“刻好了”点“刚刚好”不说假话 ==========
  {
    const nowSec = Math.floor(Date.now() / 1000);
    let resumePollPhase = "sending";
    let recentState = "stopped";
    const app = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      handler: (p, body, st) => {
        if (p === "/api/workflow" && body.action === "recent") {
          if (body.include_drafts) return { workflows: [] };
          if (recentState === "stopped") {
            return {
              workflows: [
                st.workflow("wf-stop-40", {
                  status: "cancelled",
                  display_name: "门牌续刻",
                  updated_at: nowSec - 30,
                  input: { text: "门牌续刻", material: "椴木", thickness_mm: 3 },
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
              ],
            };
          }
          return {
            workflows: [
              st.workflow("wf-stop-40", {
                status: "completed",
                display_name: "门牌续刻",
                updated_at: nowSec,
                input: { text: "门牌续刻", material: "椴木", thickness_mm: 3 },
                send_result: { running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
              }),
            ],
          };
        }
        if (p === "/api/workflow" && body.action === "resume") {
          return {
            workflow_id: body.workflow_id,
            status: "sending",
            send_result: { running: true, target: "192.0.2.10:23", lines_sent: 40, total_lines: 100 },
          };
        }
        if (p === "/api/workflow" && body.action === "status" && body.workflow_id === "wf-stop-40") {
          const done = resumePollPhase === "completed";
          return {
            ...st.workflow("wf-stop-40"),
            status: done ? "completed" : "sending",
            send_result: { running: !done, lines_sent: done ? 100 : 65, total_lines: 100, target: "192.0.2.10:23" },
          };
        }
        return null;
      },
    });
    const { context, page, st, open } = app;
    const settled = trackApiRequests(page);
    try {
      await open("/");
      await deviceConnected(page);

      const stoppedBanner = page.locator('[data-testid="home-banner"][data-banner-kind="stopped"]');
      await stoppedBanner.waitFor();
      assert.match(await stoppedBanner.innerText(), /停在 39%/);
      assert.match(await stoppedBanner.innerText(), /材料没挪动/);

      // 点“接着刻”：确认框必须写第 40 行且默认焦点在取消（回车不发）
      await stoppedBanner.getByRole("button", { name: "接着刻" }).click();
      const dlg = page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      const dlgText = await dlg.innerText();
      assert.match(dlgText, /接着刻？/, `续刻确认框标题应为大白话，实际:\n${dlgText}`);
      assert.match(dlgText, /从哪里接/, `续刻确认框应标“从哪里接”，实际:\n${dlgText}`);
      assert.match(dlgText, /第 40\s*\/\s*100 行/, `续刻确认框必须写第 40 / 100 行，实际:\n${dlgText}`);
      assert.match(dlgText, /从第 40 行接着刻/, "续刻按钮必须写从第 40 行接着刻");
      assert.doesNotMatch(dlgText, /\$X|续雕/, "续刻确认框用户文案不得出现 $X 或“续雕”");
      await snap(page, "resume-confirm-desk-light.png");

      await page.waitForTimeout(80);
      await page.keyboard.press("Enter");
      await dlg.waitFor({ state: "detached" });
      await settled();
      assert.equal(st.posts.filter((p) => p.body?.action === "resume").length, 0, "续刻确认默认焦点在取消，回车不得直接续雕");

      // 再次点击并确认续刻
      await stoppedBanner.getByRole("button", { name: "接着刻" }).click();
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await dlg.waitFor({ state: "detached" });
      // 弹窗关闭时请求可能还在路上，等它真正到达再核对；等不到就把现场写进报错
      const resumes = () => st.posts.filter((p) => p.body?.action === "resume");
      await waitUntil(() => resumes().length > 0, async () => {
        const recent = st.posts.slice(-6).map((p) => `${p.path} ${p.body?.action || ""}`).join("；");
        return `确认后发出续刻请求。弹窗：${(await dlg.allInnerTexts()).join() || "无"}；最近请求：${recent}`;
      });
      const [resumeReq] = resumes();
      assert.equal(resumeReq.body.workflow_id, "wf-stop-40");
      assert.equal(resumeReq.body.confirmed, true);

      // 后端轮询进入 completed，刷新首页看到“刻好了”横条
      resumePollPhase = "completed";
      recentState = "completed";
      await page.waitForTimeout(1_100);
      await settled();
      assert.equal(resumes().length, 1, "确认一次只发一次续刻请求");
      await open("/");
      const doneBanner = page.locator('[data-testid="home-banner"][data-banner-kind="done"]');
      await doneBanner.waitFor();
      const postsBeforeGood = st.posts.length;
      await doneBanner.getByRole("button", { name: "刚刚好" }).click();
      await doneBanner.waitFor({ state: "detached" });
      assert.doesNotMatch(await page.locator("body").innerText(), /记住了，这组参数/, "点刚刚好绝不说假话“记住了”");
      assert.equal(
        st.posts.slice(postsBeforeGood).filter((p) => p.path === "/api/feedback" || p.path === "/api/material-lab/manage").length,
        0,
        "点刚刚好不发假写入请求",
      );
      assert.deepEqual(st.errors, []);
      console.log("PASS 2/4: 首页→第40行单轨续刻 + 刻好了横条点刚刚好不说假话");
    } finally {
      await context.close();
    }
  }

  // ========== 3. 材料 → 详情 → 试刻 → 收起切页仍跟踪 → 停止 & 刷新逐层返回 ==========
  {
    let burnStatusPolls = 0;
    const app = await openApp(env, {
      kind: "local",
      viewport: PHONES.small, // 360×740 同步严检窄手机试刻停止按钮！
      theme: "light",
      handler: (p, body) => {
        if (p === "/api/material-lab/status") {
          burnStatusPolls += 1;
          return {
            calibration_id: body.calibration_id || "cal-fixture-1",
            material: "椴木",
            thickness_mm: 3,
            test_type: "card",
            status: "sending",
            send_result: { status: "sending", running: true, lines_sent: 48, total_lines: 100, target: "192.0.2.10:23" },
          };
        }
        return null;
      },
    });
    const { context, page, st, open } = app;
    const settled = trackApiRequests(page);
    try {
      await context.clock.install();
      await open("/material-lab");
      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').waitFor();
      const aluText = await page.locator('[data-testid="material-item"][data-material-name="阳极氧化铝"]').innerText();
      assert.match(aluText, /表面/, `表面类材料阳极氧化铝应显示“表面”，实际:\n${aluText}`);
      assert.doesNotMatch(aluText, /\b0\s*mm/, "表面类材料不得显示 0 mm");
      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await page.locator('[data-testid="material-detail-page"][data-material-name="椴木"]').waitFor();

      // 详情页刷新驻留
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-testid="material-detail-page"][data-material-name="椴木"]').waitFor();

      // 打开试刻 → 点开始试刻 → 确认框默认焦点在取消（回车不发）→ 确认开始试刻
      await page.locator('[data-testid="material-detail-test-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"]').waitFor();
      await page.locator('[data-testid="test-burn-start-btn"]').click();
      const dlg = page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      await page.waitForTimeout(80);
      await page.keyboard.press("Enter");
      await dlg.waitFor({ state: "detached" });
      await settled();
      assert.equal(st.posts.filter((p) => p.path === "/api/material-lab/send").length, 0, "试刻确认默认焦点取消，回车不出光");

      await page.locator('[data-testid="test-burn-start-btn"]').click();
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();

      const sentBurn = st.posts.filter((p) => p.path === "/api/material-lab/send");
      assert.equal(sentBurn.length, 1);
      const calibrationId = sentBurn[0].body.calibration_id;
      assert.ok(calibrationId);
      // 首轮状态确实落地后再切页，避免把还在路上的首轮请求当作后台轮询。
      await page.getByTestId("test-burn-progress-pct").filter({ hasText: "48%" }).waitFor();

      // 360px 窄屏停止按钮必须完整可点，绝不被切掉
      const stopBox = await page.locator('[data-testid="test-burn-stop-btn"]').boundingBox();
      assert.ok(stopBox && stopBox.x >= 0 && stopBox.x + stopBox.width <= 360 && stopBox.height >= 44, `360 宽停止按钮必须完整可点 ${JSON.stringify(stopBox)}`);
      await snap(page, "test-burn-run-phone360-light.png");

      // 收起并切到首页，外壳仍继续跟踪轮询
      await page.locator('[data-testid="test-burn-minimize-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"]').waitFor({ state: "detached" });
      await page.locator('[data-testid="phone-tabbar"] button', { hasText: "首页" }).click();
      await page.locator('[data-page="home"]').waitFor();
      await page.clock.pauseAt(new Date(await page.evaluate(() => Date.now() + 250)));
      const pollsAfterNav = burnStatusPolls;
      // startJobPolling 在上轮响应处理结束后才排下一个 1 秒定时器。
      // 浏览器时钟推进原来的 1.1 秒，等这一轮同一任务的响应送达。
      const [poll] = await Promise.all([
        page.waitForResponse((res) => res.url().endsWith("/api/material-lab/status")
          && res.request().postDataJSON()?.calibration_id === calibrationId, { timeout: 1_100 }),
        page.clock.fastForward(1_100),
      ]);
      await page.clock.resume();
      assert.equal((await poll.json()).result.calibration_id, calibrationId);
      assert.ok(burnStatusPolls > pollsAfterNav, "切回首页后外壳 useTestBurn 必须继续跟踪轮询");

      // 回到材料页重开试刻直接接上第 2 步，点停止直发 emergency_stop（无确认框）
      await page.locator('[data-testid="phone-tabbar"] button', { hasText: "材料" }).click();
      await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await page.locator('[data-testid="material-detail-test-btn"]').click();
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();
      const estopBefore = st.posts.filter(isEstop).length;
      await page.locator('[data-testid="test-burn-stop-btn"]').click();
      const burnStopDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: "已发送急停" });
      await burnStopDlg.waitFor({ timeout: 5_000 });
      const burnStopText = await burnStopDlg.innerText();
      assert.match(burnStopText, /软件停止不等于断电|实体急停/);
      const burnEstops = st.posts.filter(isEstop).slice(estopBefore);
      assert.equal(burnEstops.length, 1, "试刻停止立即发出一次 emergency_stop");
      assert.equal(burnEstops[0].body.host, undefined, "停哪台由后端决定");
      await burnStopDlg.locator('[data-dialog-action="confirm"]').click();
      await burnStopDlg.waitFor({ state: "detached" });
      assert.equal(await page.locator('[data-testid="test-burn-sheet"]').getAttribute("data-test-step"), "1", "停止后等待后端终态不退回第 1 步");

      // 关弹层测试手机顶部返回逐层回到材料列表，再进让它刻得更准刷新并返回
      await page.locator('[data-testid="test-burn-minimize-btn"]').click();
      await page.locator('[data-testid="phone-back-btn"]').click();
      await page.locator('[data-testid="materials-page"]').waitFor();
      await page.locator('[data-testid="materials-fine-cal-btn"]').click();
      await page.locator('[data-testid="fine-cal-page"]').waitFor();
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-testid="fine-cal-page"]').waitFor();
      await page.locator('[data-testid="phone-back-btn"]').click();
      await page.locator('[data-testid="materials-page"]').waitFor();
      assert.deepEqual(st.errors, []);
      console.log("PASS 3/4: 材料→详情刷新→360宽试刻→收起切页跟踪→停止→让它刻得更准逐层返回");
    } finally {
      await context.close();
    }
  }

  // ========== 4. 辅入口：未连机器点先连接、已连点移动激光头、SVG 转画板零上传、最近刻过/草稿回填不重发 ==========
  {
    const uploads = [];
    const app = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      connected: false,
      theme: "light",
      handler: (p, body, st) => {
        if (p === "/api/connection/check") return { connected: false, network_connected: false, summary: "未连接" };
        if (p === "/api/safe-action" && body.action === "emergency_stop") {
          const candidate = body.startup_candidate;
          return estopReply(false, "设备连接失败", `${candidate.host}:${candidate.telnet_port}`);
        }
        if (p.startsWith("/api/upload")) {
          uploads.push(p);
          return { file_path: "uploads/bad.svg" };
        }
        if (p === "/api/workflow" && body.action === "recent") {
          if (body.include_drafts) {
            return {
              workflows: [
                st.workflow("wf-draft-1", {
                  draft: true,
                  status: "preview_ready",
                  display_name: "草稿祝福",
                  input: { text: "草稿祝福", material: "椴木", thickness_mm: 3 },
                }),
              ],
            };
          }
          return {
            workflows: [
              st.workflow("wf-recent-x", {
                status: "completed",
                display_name: "老作品",
                input: { text: "老作品", material: "椴木", thickness_mm: 3 },
              }),
            ],
          };
        }
        return null;
      },
    });
    const { context, page, st, open } = app;
    try {
      await open("/");
      // 4a. 启动自动连接已失败、还没连上过时按急停：带上启动那台 192.0.2.10 给后端去连，没发成就明说并请按实体急停
      await page.waitForTimeout(800); // 等 600ms 启动探测返回未连接
      const estopCountBeforeUnconnected = st.posts.filter(isEstop).length;
      await estopButton(page).click();
      const unconnectedDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: "急停未确认" });
      await unconnectedDlg.waitFor({ timeout: 5_000 });
      const unconnectedText = await unconnectedDlg.innerText();
      assert.match(unconnectedText, /192\.0\.2\.10:\d+：设备连接失败。请立即使用实体急停/, `未连机器首页急停提示不符: ${unconnectedText}`);
      assert.doesNotMatch(unconnectedText, /已发送急停/);
      await unconnectedDlg.locator('[data-dialog-action="confirm"]').click();
      await unconnectedDlg.waitFor({ state: "detached" });
      const unconnectedEstops = st.posts.filter(isEstop).slice(estopCountBeforeUnconnected);
      assert.deepEqual(
        unconnectedEstops.map((e) => [e.body.host, e.body.startup_candidate?.host]),
        [[undefined, "192.0.2.10"]],
        "自动连接已经失败，只发这一次，不排队等以后补发",
      );

      // 点最近刻过 → 回填文字并开 MakeSheet，绝不重发
      await page.locator('[data-testid="work-item"][data-work-id="wf-recent-x"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-text-input"]').inputValue(), "老作品");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(st.posts.filter((p) => p.body?.action === "confirm_send").length, 0);

      // 未连机器点“先连接雕刻机” → 打开连接弹窗
      await page.locator('[data-testid="make-primary-btn"]').filter({ hasText: "先连接雕刻机" }).click();
      await page.locator("#device-connection-modal").waitFor();
      await page.locator("#device-conn-close").click();
      await page.locator("#device-connection-modal").waitFor({ state: "detached" });

      // 关弹层，点首页草稿横条 → 回填“草稿祝福”
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      await page.locator('[data-testid="home-banner-more"]').click();
      const draftBanner = page.locator('[data-testid="home-banner"][data-banner-kind="draft"]');
      await draftBanner.waitFor();
      await draftBanner.click();
      await page.locator('[data-testid="make-sheet"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-text-input"]').inputValue(), "草稿祝福");
      await page.keyboard.press("Escape");

      // 打开文件直唤选文件选 SVG → 零上传转入画板 /draw，且全程不闪空开刻弹层
      await page.evaluate(() => {
        window.__makeSheetFlashed = false;
        window.__makeSheetObs = new MutationObserver(() => {
          if (document.querySelector('[data-testid="make-sheet"]')) window.__makeSheetFlashed = true;
        });
        window.__makeSheetObs.observe(document.body, { subtree: true, childList: true });
      });
      const [svgChooser] = await Promise.all([
        page.waitForEvent("filechooser"),
        page.locator('[data-testid="home-make-gcode"]').click(),
      ]);
      await svgChooser.setFiles({
        name: "shape.svg",
        mimeType: "image/svg+xml",
        buffer: Buffer.from(SIMPLE_SVG, "utf8"),
      });
      await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 8_000 });
      const flashed = await page.evaluate(() => {
        window.__makeSheetObs?.disconnect();
        return Boolean(window.__makeSheetFlashed);
      });
      assert.equal(flashed, false, "首页选 SVG 直达画板期间不得闪现空开刻弹层");
      assert.equal(uploads.length, 0, "SVG 必须本地清洗转画板，绝不上传后端");

      // 连上机器后，创作弹层点“移动激光头”跳转到 /device/laser
      st.connected = true;
      await open("/");
      await deviceConnected(page);
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor();
      await page.locator('[data-testid="make-sheet"]').getByText("移动激光头").click();
      await page.waitForFunction(() => location.pathname === "/device/laser/jog", null, { timeout: 5_000 });
      await page.locator("#laser-jog").waitFor();
      await page.keyboard.press("Escape");
      await page.waitForFunction(() => location.pathname === "/device/laser");
      assert.deepEqual(st.errors, []);
      console.log("PASS 4/5: 辅入口与未连机器首页急停（不猜旧表单、SVG转画板零上传）");
    } finally {
      await context.close();
    }
  }

  // ========== 5. 安全组合：连 A 任务在 B 且 B 失败、确认框开着时空跑被关、activeJobs 禁发与 pollSafetyNotice 底栏可见 ==========
  {
    let dryRunOn = true;
    let statusFail = false;
    const app = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [{ job_id: "wf-b-fail", workflow_id: "wf-b-fail", target: "192.0.2.11:23", state: "running", lines_sent: 10, total_lines: 100 }],
      handler: (p, body, st) => {
        if (p === "/api/system/info") {
          return {
            version: "0.6.0",
            launch_generation: "a".repeat(32), mcp: { connected: false },
            voice: { mode: "official", phase: "idle", level: 0 },
            active_job_count: st.jobs.length,
            pending_approval_sig: "",
            ai_preview_sig: "",
            can_edit_operator_settings: true,
            can_write_reference_data: true,
            can_acknowledge_stop: true,
            machine_profiles: { targets: {} },
            laser_framing_shape: "box",
            laser_engrave_route: "vector",
            laser_text_origin: "center",
            laser_dry_run_enabled: dryRunOn,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
            laser_dry_run_remaining_seconds: dryRunOn ? 1200 : 0,
            laser_connected: true,
            laser_connected_target_key: "network:192.0.2.10:23",
            laser_live_status: { state: "Idle", raw: "<Idle>", target_key: "network:192.0.2.10:23", local_active: st.jobs.length > 0 },
          };
        }
        if (p === "/api/safe-action" && body.action === "emergency_stop") {
          const failed = estopReply(false, "写入超时", "192.0.2.11:23");
          const stopped = estopReply(true, "急停 0x18 已发送", "192.0.2.10:23");
          return { httpStatus: 400, body: { ...failed.body, targets: [...failed.body.targets, ...stopped.body.targets] } };
        }
        if (p === "/api/workflow" && body.action === "status") {
          if (statusFail) {
            return { httpStatus: 500, body: { success: false, result: "后端查询失败" } };
          }
          return {
            ...st.workflow(body.workflow_id),
            status: "sending",
            send_result: { running: true, target: "192.0.2.10:23", lines_sent: 10, total_lines: 100 },
          };
        }
        return null;
      },
    });
    const { context, page, st, open } = app;
    try {
      await open("/");
      await deviceConnected(page);

      // 5a. 连着 A（192.0.2.10:23）、任务在 B（192.0.2.11:23）且 B 写出失败：
      //     必须明确弹出 B 没停住、请用实体急停，绝不能只说 A 已发送
      await estopButton(page).click();
      const bFailDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: "急停未确认" });
      await bFailDlg.waitFor({ timeout: 5_000 });
      const bFailText = await bFailDlg.innerText();
      assert.match(bFailText, /192\.0\.2\.11:23/, `必须明确指出 B 没停住: ${bFailText}`);
      assert.match(bFailText, /写入超时/);
      assert.match(bFailText, /实体急停/);
      await bFailDlg.locator('[data-dialog-action="confirm"]').click();
      await bFailDlg.waitFor({ state: "detached" });
      // 关掉 B 的失败提示后，才轮到 A 的已发送
      const aSentDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: "已发送急停" });
      assert.match(await aSentDlg.innerText(), /192\.0\.2\.10:23/);
      await aSentDlg.locator('[data-dialog-action="confirm"]').click();
      await aSentDlg.waitFor({ state: "detached" });

      await page.locator("#job-progress-minimize").click();
      // 5b. 外壳 activeJobs 有其他运行中任务（语音/试刻/重启前）时，打开创作弹层，“开始雕刻”必须禁用且底栏明说原因
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor();
      await page.locator('[data-testid="make-text-input"]').fill("安全复查");
      await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
      assert.equal(await page.locator('[data-testid="make-primary-btn"]').isDisabled(), true, "外壳 activeJobs 有其他任务时开始雕刻必须禁用");
      assert.match(await page.locator('[data-testid="make-hint"]').innerText(), /其他任务正在运行|待确认停机/);

      // 5c. 清除其他任务后恢复可点；空跑开着点开刻弹空跑确认框，确认框开着时空跑被关，点确认必须拦截零 confirm_send
      st.jobs = [];
      await page.locator('[data-testid="make-primary-btn"]:enabled').filter({ hasText: "开始雕刻" }).waitFor({ timeout: 6_000 });
      await page.locator('[data-testid="make-primary-btn"]').click();
      const dryDlg = page.locator('[data-testid="app-dialog"]');
      await dryDlg.waitFor();
      assert.match(await dryDlg.innerText(), /空跑/);
      // 模拟确认框开着时后端空跑关闭，并同步到前端（等待一次 system/info 刷新）
      dryRunOn = false;
      await page.waitForTimeout(1_800);
      await dryDlg.locator('[data-dialog-action="confirm"]').click();
      const blockedDlg = page.locator('[data-testid="app-dialog"]').filter({ hasText: /空跑状态已变化|空跑模式已关闭/ });
      await blockedDlg.waitFor({ timeout: 5_000 });
      await blockedDlg.locator('[data-dialog-action="confirm"]').click();
      await blockedDlg.waitFor({ state: "detached" });
      assert.equal(
        st.posts.filter((p) => p.body?.action === "confirm_send").length,
        0,
        "确认框开着时空跑被关，绝不得发出 confirm_send 真出光",
      );

      // 5d. 开刻后轮询遇到后端故障：MakeSheet 底栏必须显示“状态未知…机器可能仍在运行”
      statusFail = true;
      await page.locator('[data-testid="make-primary-btn"]:enabled').click();
      const sendDlg = page.locator('[data-testid="app-dialog"]');
      await sendDlg.waitFor();
      await sendDlg.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });
      // 新任务面板自动打开，即便后台没有返回任务列表，也保留本次发送的停止操作。
      const unknownPanel = page.locator("#job-progress-dock");
      await unknownPanel.filter({ hasText: /状态未知.*机器可能仍在运行/ }).waitFor({ timeout: 6_000 });
      assert.ok(await unknownPanel.getByRole("button", { name: /停下来/ }).isEnabled());
      await page.locator("#job-progress-minimize").click();
      // 重新打开创作弹层：底栏必须展示 pollSafetyNotice
      await page.locator('[data-testid="home-make-text"]').click();
      await page.locator('[data-testid="make-sheet"]').waitFor();
      await page.locator('[data-testid="make-hint"]').filter({ hasText: /状态未知.*机器可能仍在运行/ }).waitFor({ timeout: 6_000 });
      assert.deepEqual(st.errors, []);
      console.log("PASS 5/5: 连A任务B失败、activeJobs禁发、确认框开着空跑关闭拦截、pollSafetyNotice底栏可见");
    } finally {
      await context.close();
    }
  }

  // ========== 5. 截图验收矩阵（电脑 & 手机 × 浅色 & 深色） ==========
  if (shotDir) {
    const combos = [
      { tag: "desk-light", kind: "desktop", viewport: { width: 1440, height: 900 }, theme: "light" },
      { tag: "desk-dark", kind: "desktop", viewport: { width: 1440, height: 900 }, theme: "dark" },
      { tag: "phone-light", kind: "local", viewport: PHONES.portrait, theme: "light" },
      { tag: "phone-dark", kind: "local", viewport: PHONES.portrait, theme: "dark" },
    ];
    for (const c of combos) {
      const app = await openApp(env, { kind: c.kind, viewport: c.viewport, theme: c.theme });
      const { context, page, open } = app;
      try {
        await open("/");
        await deviceConnected(page);
        await snap(page, `home-${c.tag}.png`);

        await page.locator('[data-testid="home-make-text"]').click();
        await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
        await snap(page, `make-text-${c.tag}.png`);
        await page.keyboard.press("Escape");
        await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });

        await open("/material-lab");
        await page.locator('[data-testid="material-item"]').first().waitFor();
        await snap(page, `materials-${c.tag}.png`);

        await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
        await page.locator('[data-testid="material-detail-page"]').waitFor();
        await snap(page, `material-detail-${c.tag}.png`);

        await page.locator('[data-testid="material-detail-test-btn"]').click();
        await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"]').waitFor();
        await page.locator('[data-testid="test-burn-start-btn"]').click();
        const dlg = page.locator('[data-testid="app-dialog"]');
        await dlg.waitFor();
        await dlg.locator('[data-dialog-action="confirm"]').click();
        await page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();
        await snap(page, `test-burn-run-${c.tag}.png`);
        await page.locator('[data-testid="test-burn-minimize-btn"]').click();

        await open("/material-lab?view=fix");
        await page.locator('[data-testid="fine-cal-page"]').waitFor();
        await snap(page, `fine-cal-${c.tag}.png`);
      } finally {
        await context.close();
      }
    }
    // 额外补拍 360px 窄手机深色试刻第 2 步
    const narrowDark = await openApp(env, { kind: "local", viewport: PHONES.small, theme: "dark" });
    try {
      await narrowDark.open("/material-lab");
      await narrowDark.page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
      await narrowDark.page.locator('[data-testid="material-detail-test-btn"]').click();
      await narrowDark.page.locator('[data-testid="test-burn-start-btn"]').click();
      const dlg = narrowDark.page.locator('[data-testid="app-dialog"]');
      await dlg.waitFor();
      await dlg.locator('[data-dialog-action="confirm"]').click();
      await narrowDark.page.locator('[data-testid="test-burn-sheet"][data-test-step="1"]').waitFor();
      await snap(narrowDark.page, "test-burn-run-phone360-dark.png");
    } finally {
      await narrowDark.context.close();
    }
  }

  console.log("WIRED_FLOW_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
