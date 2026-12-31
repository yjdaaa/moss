// 完整外壳、回环 mock。窄屏审批使用桌面会话验证布局，不给手机增加审批权。
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const out = process.env.MOSS_RUN_SHOTS;
if (out) await mkdir(out, { recursive: true });
const job = {
  job_id: "job-a", workflow_id: "wf-a", mode: "network", target: "192.0.2.10:23",
  state: "running", phase: "streaming", lines_sent: 37, total_lines: 100, elapsed_ms: 62000,
};
const other = { ...job, job_id: "job-b", workflow_id: "wf-b", target: "192.0.2.11:23", lines_sent: 12 };
function request(id) {
  const now = Math.floor(Date.now() / 1000);
  return {
    approval_id: "ap-" + id, status: "pending", created_at: now, kind: "workflow_confirm_send",
    target_record: "wf-" + id, source: "gateway", digest: id.repeat(64),
    summary: "请确认开刻 " + id, expires_at: now + 120, target: { mode: "network", label: job.target },
  };
}
const wake = page => page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));

async function checkLayout(page, panel, name) {
  await page.evaluate(() => document.fonts.ready);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth));
  const hit = await page.locator("#nav-estop").evaluate(el => {
    const r = el.getBoundingClientRect();
    return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest("button")?.id;
  });
  assert.ok(["nav-estop", "app-dialog-estop", "send-estop"].includes(hit), name + " 右上角急停可达");
  if (page.viewportSize().width <= 390) {
    const small = await panel.locator("button:visible").evaluateAll(list => list.filter(el => {
      const r = el.getBoundingClientRect();
      return r.width < 44 || r.height < 44;
    }).map(el => el.id || el.textContent));
    assert.deepEqual(small, [], name + " 触摸目标");
  }
  if (out) await page.screenshot({ path: join(out, name + ".png"), animations: "disabled" });
}

async function runScene(env, opts, label) {
  let offline = false;
  const { page, context, open, st } = await openApp(env, {
    ...opts, jobs: [job],
    handler(path, body, state) {
      if (path === "/api/jobs/stop-targets" && offline) return { httpStatus: 503, body: { success: false } };
      if (path === "/api/workflow" && body.action === "cancel") {
        state.jobs = state.jobs.filter(j => j.workflow_id !== body.workflow_id);
        return { workflow_id: body.workflow_id, status: "cancelled" };
      }
      return null;
    },
  });
  try {
    st.recent = [st.workflow("wf-a", { status: "sending", display_name: "山野木牌", send_result: { ...job, last_status_report: "<Run|Ov:90,100,120>" } })];
    await open("/");
    const panel = page.locator("#job-progress-dock");
    await panel.getByText("山野木牌", { exact: true }).waitFor();
    await panel.getByAltText("作品预览").waitFor();
    assert.match(await panel.innerText(), /椴木.*40.*15/s);
    assert.match(await panel.innerText(), /37%.*只停这条任务.*记住刻到哪/s);
    assert.equal(await panel.getByText(/暂停|接着走/).count(), 0);
    await checkLayout(page, panel, "run-" + label);
    await panel.getByRole("button", { name: "微调" }).click();
    await panel.getByRole("group", { name: "实时功率与速度" }).waitFor();
    assert.match(await panel.innerText(), /进给 90% · 快移 100% · 主轴 120%/);
    await page.locator("#job-progress-minimize").click();
    await page.getByTestId("home-run").click();
    await page.locator("#job-progress-minimize").click();
    await page.locator("#nav-hardware-status").click();
    await panel.waitFor();
    await page.locator("#job-progress-minimize").click();
    await open("/device/laser");
    assert.equal(await page.getByRole("group", { name: "实时功率与速度" }).count(), 0);
    await page.locator("#laser-open-task").click();
    await panel.getByRole("button", { name: "微调" }).waitFor();
    assert.equal(st.posts.some(p => p.path === "/api/safe-action"), false);
    await open("/");
    await panel.getByText("山野木牌", { exact: true }).waitFor();
    st.jobs = [job, other];
    await wake(page);
    await page.locator("#job-progress-cancel-1").waitFor();
    await checkLayout(page, panel, "two-" + label);
    if (label !== "desktop-light") return;
    // 双机只停所选的一条，另一条仍有独立进度与停止入口。
    await page.locator("#job-progress-cancel-0").click();
    await page.locator('[data-dialog-action="confirm"]').click();
    await panel.locator('[title="任务标识：wf-a"]').waitFor({ state: "detached" });
    assert.deepEqual(st.posts.filter(p => p.body.action === "cancel").map(p => p.body), [{ action: "cancel", workflow_id: "wf-a" }]);
    assert.match(await panel.innerText(), /12%/);
    assert.deepEqual(st.jobs, [other]);
    // 轮询失败保留操作，旧百分比不再代表进度。
    offline = true;
    await wake(page);
    await panel.getByText(/状态未知，机器可能/).waitFor();
    assert.doesNotMatch(await panel.innerText(), /12%|已停止|刻好了/);
    assert.ok(await page.locator("#job-progress-cancel-0").isEnabled());
    assert.ok(await page.locator("#job-progress-estop-0").isEnabled());
    await checkLayout(page, panel, "offline");
    offline = false;
    st.jobs = [];
    await wake(page);
    await page.locator("#job-progress-ended").waitFor();
    assert.doesNotMatch(await panel.innerText(), /刻好了|已停止/);
    assert.equal(await page.locator("#job-progress-ended").innerText(), "已结束");
    st.jobs = [{ ...job, job_id: "framing-1", workflow_id: "framing-1" }];
    await wake(page);
    await page.locator("#job-progress-pause-0").waitFor();
    await checkLayout(page, panel, "frame");
    st.jobs = [job];
    st.recent = [st.workflow("wf-a", { status: "sending", send_result: { ...job, dry_run: true } })];
    await wake(page);
    await panel.getByText("空跑，不出光").waitFor();
    await checkLayout(page, panel, "dry");
    // 按顶栏急停作废原来的温和停止确认，急停只发一次。
    await page.locator("#job-progress-cancel-0").click();
    await page.locator('[data-dialog-action="confirm"]').waitFor();
    await page.locator("#nav-estop").click();
    await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor();
    assert.equal(st.posts.filter(p => p.body.action === "emergency_stop").length, 1);
    assert.equal(st.posts.filter(p => p.body.action === "cancel").length, 1);
    await page.keyboard.press("Escape");
    st.jobs = [{ ...job, state: "unknown" }];
    st.recent = [st.workflow("wf-a", { status: "cancelled", send_result: { can_resume: false, error: "急停" } })];
    await wake(page);
    // 任务面板保留“进度未知”与该机器急停，不重复红条确认按钮与警告文案
    await panel.getByText("进度未知").waitFor();
    assert.equal(await page.locator("#job-progress-ack-0").count(), 0);
    assert.ok(await page.locator("#job-progress-estop-0").isEnabled());
    assert.doesNotMatch(await panel.innerText(), /接着刻|刻好了|已停止/);
    await page.locator("#job-progress-minimize").click();
    const halt = page.locator("#emergency-alert-bar");
    await halt.getByText("已经按了急停").waitFor();
    assert.match(await halt.innerText(), /停稳/);
    assert.equal(await page.getByText("接着刻").count(), 0);
    await checkLayout(page, halt, "halt");
    assert.deepEqual(st.errors, []);
  } finally { await context.close(); }
}

async function askScene(env, opts, label) {
  const { page, context, open, st } = await openApp(env, {
    ...opts, approvals: [request("a")],
    handler(path, body, state) {
      if (path.endsWith("/approve")) {
        state.approvals = [];
        return { result: state.workflow(path.includes("ap-b") ? "wf-b" : "wf-a", { status: "sending", send_result: job }) };
      }
      if (body.action === "status" && body.workflow_id && !state.approvals.length) {
        return state.workflow(body.workflow_id, { status: "sending", send_result: { ...job, running: true } });
      }
      return null;
    },
  });
  try {
    await open("/");
    const panel = page.locator("#approval-card");
    const check = panel.getByRole("checkbox");
    const approve = page.locator("#approval-approve");
    await panel.getByAltText("刀路预览").waitFor();
    await checkLayout(page, panel, "ask-" + label);
    assert.ok(await approve.isDisabled());
    await check.check();
    assert.ok(await approve.isEnabled());
    if (label === "desktop-light") {
      st.approvals = [request("b")];
      await wake(page);
      await page.waitForFunction(
        () => document.getElementById("approval-card")?.textContent?.includes("请确认开刻 b"),
        null,
        { timeout: 15000 },
      );
      assert.ok(!await check.isChecked());
      assert.ok(await approve.isDisabled());
      await check.check();
      await page.locator("#nav-estop").click();
      await panel.waitFor({ state: "detached" });
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor();
      await page.keyboard.press("Escape");
      await page.locator("#nav-approvals").click();
      assert.ok(!await check.isChecked());
      assert.ok(await approve.isDisabled());
      assert.equal(st.posts.filter(p => p.body.action === "emergency_stop").length, 1);
      assert.equal(st.posts.filter(p => p.path.endsWith("/approve")).length, 0);
      await check.check();
    }
    await approve.click();
    const send = page.locator("#send-overlay");
    await send.getByText(/已确认 37/).waitFor();
    await checkLayout(page, send, "send-" + label);
    await send.getByText("收起").click();
    await page.locator("#nav-hardware-status").click();
    await send.waitFor();
    assert.equal(st.posts.filter(p => p.path.endsWith("/approve")).length, 1);
    assert.equal(st.posts.filter(p => p.body.action === "cancel").length, 0);
    assert.deepEqual(st.errors, []);
  } finally { await context.close(); }
}

async function bannerScene(env, opts, label) {
  const { page, context, open, st } = await openApp(env, { ...opts, recent: [] });
  try {
    const send_result = { ...job, can_resume: true, resume_boundary_source: "device_hold_ln",
      resumable_from_line: 37, lines_completed: 37 };
    st.recent = [st.workflow("wf-a", { status: "cancelled", display_name: "山野木牌", send_result })];
    await open("/");
    const stopped = page.locator('[data-banner-kind="stopped"]');
    await stopped.getByRole("button", { name: "接着刻" }).waitFor();
    assert.match(await stopped.innerText(), /材料没挪动/);
    await checkLayout(page, stopped, "stopped-" + label);
    st.recent = [st.workflow("wf-a", { status: "completed", display_name: "山野木牌",
      updated_at: Math.floor(Date.now() / 1000), send_result: { ...job, running: false, lines_sent: 100 } })];
    await wake(page);
    const done = page.locator('[data-banner-kind="done"]');
    await done.getByText("刚刚好").waitFor();
    await checkLayout(page, done, "done-" + label);
    st.recent = [];
    st.live = { state: "Alarm", raw: "<Alarm>", non_idle: true, target_key: "network:" + job.target };
    await open("/");
    const alarm = page.locator("#emergency-alert-bar");
    await alarm.getByText("雕刻机报警了").waitFor();
    assert.ok(await alarm.getByText("解除报警").isVisible());
    assert.equal(await page.locator('[data-banner-kind="alarm"]').count(), 0);
    assert.equal(await page.locator("#job-progress-dock").count(), 0);
    await checkLayout(page, alarm, "alarm-" + label);
    assert.deepEqual(st.errors, []);
  } finally { await context.close(); }
}

const env = await openAppEnv();
try {
  for (const phone of [false, true]) {
    for (const theme of ["light", "dark"]) {
      const label = (phone ? "phone-" : "desktop-") + theme;
      const viewport = phone ? { width: 390, height: 844 } : { width: 1440, height: 900 };
      const opts = { viewport, theme, kind: "desktop", touch: phone };
      await runScene(env, opts, label);
      await askScene(env, opts, label);
      await bannerScene(env, opts, label);
    }
  }
} finally { await env.close(); }
