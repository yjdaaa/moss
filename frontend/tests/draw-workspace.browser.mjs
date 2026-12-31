// 新画板贯通测试。整站假后端，禁止向硬件写入。
import assert from "node:assert/strict";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const env = await openAppEnv();
const previews = [];
let firstPreviewAt = 0;
let failure = "";
let release;
let pauseNext = false;
let sent = null;
const { page, st, open, context } = await openApp(env, {
  kind: "desktop", viewport: { width: 1360, height: 850 }, theme: "light",
  handler: async (path, body, state) => {
    if (path === "/api/draw/state") return { exists: true, scene: JSON.stringify({ elements: [] }) };
    if (path === "/api/draw/preview") {
      previews.push(body);
      firstPreviewAt ||= Date.now();
      if (pauseNext) {
        pauseNext = false;
        await new Promise((resolve) => { release = resolve; });
      }
      if (failure) {
        const code = failure;
        failure = "";
        return { httpStatus: code === "draft_not_found" ? 404 : 409,
          body: { success: false, result: code, detail: { error_code: code } } };
      }
      const record = state.workflow("draw-" + previews.length);
      const width = 40 + previews.length;
      return {
        ...record, draft: true, source_type: "draw",
        artifacts: { ...record.artifacts, origin: body.origin, width_mm: width,
          frame_mm: body.origin === "center"
            ? { min_x: -width / 2, max_x: width / 2, min_y: -7.5, max_y: 7.5 }
            : { min_x: 0, max_x: width, min_y: 0, max_y: 15 } },
        draw_lab: { content_fingerprint: "b".repeat(64), job_summary: {
          can_send: true, mode: "vector", material: "椴木", requested_thickness_mm: 3,
          actual_width_mm: width, actual_height_mm: 15, estimated_seconds: 16,
        } },
      };
    }
    if (path === "/api/workflow" && body.action === "confirm_send") {
      sent = { workflow_id: body.workflow_id, status: "sending", send_result: {
        running: true, target: "192.0.2.10:23", lines_sent: 1, total_lines: 100,
      } };
      return sent;
    }
    if (path === "/api/workflow" && body.action === "status" && sent) return sent;
  },
});
const goto = async (path) => {
  await page.evaluate((url) => {
    history.pushState({}, "", url);
    dispatchEvent(new PopStateEvent("popstate"));
  }, path);
  await page.locator("#draw-keepalive").waitFor({ state: path === "/draw" ? "visible" : "hidden" });
};
const deviceConnected = (target = page) => target.getByText(/雕刻机已连接|正在雕刻/).first().waitFor();
const ready = () => page.locator("#draw-dock-send-btn:enabled").filter({ hasText: "开始雕刻" }).waitFor();
const blocked = async () => {
  for (const id of ["#draw-frame", "#draw-dock-send-btn"]) assert.ok(await page.isDisabled(id), id);
};
const shape = async (type) => {
  await page.click("#draw-tool-shape");
  await page.click("#draw-tool-" + type);
};
const origin = async (value) => {
  await page.click("#draw-size");
  await page.locator("#draw-origin").getByRole("radio", { name: value === "center" ? "图案正中间" : "图案左下角" }).click();
  await page.click("#draw-panel-close");
};
const confirms = () => st.posts.filter((p) => p.body.action === "confirm_send");
page.setDefaultTimeout(8500);
try {
  await open("/draw");
  await deviceConnected();
  await page.getByText("想画什么？").waitFor();
  await page.click("#draw-tool-shape");
  const drawnAt = Date.now();
  await page.click("#draw-tool-star");
  await blocked();
  const stored = () => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}").elements?.length || 0;
  assert.equal(await page.evaluate(stored), 0, "未到自动保存时刻");
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  assert.equal(await page.evaluate(stored), 1, "离开页面时补存尚未写入的图形");
  await ready();
  assert.equal(previews.length, 1);
  // 按请求真正发出的时刻算，机器再忙也不会误判
  assert.ok(firstPreviewAt - drawnAt >= 480, `停手约半秒后才提交：${firstPreviewAt - drawnAt} ms`);
  assert.equal(previews[0].draft, true);
  assert.equal(previews[0].origin, "center");
  assert.match(previews[0].image_data_url, /^data:image\/png;base64,/);
  const canvas = await page.locator("#draw-keepalive canvas.interactive").elementHandle();
  await goto("/");
  await goto("/draw");
  assert.ok(await canvas.evaluate((el) => el === document.querySelector("#draw-keepalive canvas.interactive")));
  await page.click("#draw-undo");
  await page.getByText("想画什么？").waitFor();
  await page.evaluate(() => window.dispatchEvent(new Event("beforeunload")));
  assert.equal(await page.evaluate(stored), 0, "关窗前补存空画布");
  await page.click("#draw-redo");
  await ready();
  const light = previews.at(-1).image_data_url;
  await page.evaluate(async () => (await import("/src/ui/theme.js")).setThemePref("dark"));
  await page.locator('html[data-theme="dark"]').waitFor();
  await page.click("#draw-dock-preview-summary");
  await page.click("#draw-dock-preview-btn");
  await page.click('[data-dialog-action="confirm"]');
  await page.click("#draw-panel-close");
  await ready();
  assert.ok(light === previews.at(-1).image_data_url, "主题切换前后雕刻 PNG 逐字节一致");

  const previous = previews.length;
  pauseNext = true;
  await shape("triangle");
  await blocked();
  for (let i = 0; !release && i < 80; ++i) await page.waitForTimeout(50);
  assert.ok(release);
  assert.equal(previews.at(-1).replace_draft_id, "draw-" + previous);
  await page.click("#draw-tab-craft-btn");
  await page.locator("#draw-vector-style").getByRole("radio", { name: "填满" }).click();
  await page.click("#draw-panel-close");
  await blocked();
  release();
  await page.waitForTimeout(200);
  await blocked();
  assert.doesNotMatch(await page.innerText("#draw-size"), /mm/);
  await ready();
  assert.equal(previews.length, previous + 2);
  assert.equal(previews.at(-1).vector_style, "fill");
  assert.equal(previews.at(-1).replace_draft_id, "draw-" + (previous + 1));

  for (const [code, value] of [["draft_not_found", "lower_left"], ["workflow_id_conflict", "center"]]) {
    failure = code;
    const count = previews.length;
    await origin(value);
    await blocked();
    await ready();
    assert.equal(previews.length, count + 2);
    assert.equal(previews.at(-2).replace_draft_id, "draw-" + count);
    assert.equal(previews.at(-1).origin, value);
    assert.equal("replace_draft_id" in previews.at(-1), false);
    await page.click("#draw-frame");
    const note = await page.innerText('[data-testid="app-dialog"]');
    assert.match(note, value === "center" ? /图案正中间/ : /左下角起点/);
    assert.match(note, /激光保持关闭/);
    await page.click('[data-dialog-action="cancel"]');
  }
  assert.equal(st.posts.some(({ path }) => path === "/api/device/framing"), false);
  failure = "device_busy";
  const before = previews.length;
  await origin("lower_left");
  const retry = page.getByRole("button", { name: "重试预览" });
  await retry.waitFor();
  await page.waitForTimeout(800);
  assert.equal(previews.length, before + 1, "设备忙不偷偷重试");
  assert.equal(await page.locator("#draw-dock-send-btn:enabled, #draw-frame:enabled").count(), 0);
  await retry.click();
  await ready();
  await page.click("#draw-dock-send-btn");
  await page.locator("#draw-confirm-cancel:focus").waitFor();
  const confirmText = await page.innerText("#draw-confirm");
  assert.match(confirmText, /刻什么\s*画板图案/);
  assert.match(confirmText, /材料\s*椴木 3 mm/);
  assert.match(confirmText, /大小\s*\d+ × 15 mm/);
  assert.match(confirmText, /时间\s*约 16 秒/);
  assert.match(confirmText, /戴好护目镜/);
  assert.equal((await page.innerText("#send-confirm-submit-btn")).trim(), "确认开刻");
  assert.match(await page.innerText("#draw-confirm-origin"), /左下角/);
  await page.focus("#send-confirm-submit-btn");
  await page.keyboard.press("Enter");
  assert.equal(confirms().length, 0);
  await page.click("#send-confirm-submit-btn");
  await page.locator("#draw-confirm").waitFor({ state: "detached" });
  assert.equal(confirms().length, 1);
  assert.equal(sent.workflow_id, "draw-" + previews.length);
  await goto("/");
  await page.locator("#nav-estop, #app-dialog-estop").last().click();
  const stops = () => st.posts.filter((p) => p.path === "/api/safe-action" && p.body.action === "emergency_stop");
  for (let i = 0; !stops().length && i < 60; ++i) await page.waitForTimeout(50);
  assert.ok(stops().every(({ body }) => body.confirmed && !body.host && !body.job_id), "停哪台由后端决定");
  assert.equal(confirms().length, 1);
  assert.deepEqual(st.errors, []);

  // 新浏览器上下文，测试白色遮盖与清空、撤销边界，隔离前一个在途任务。
  const next = await openApp(env, { kind: "desktop", viewport: { width: 1280, height: 760 } });
  const board = next.page;
  board.setDefaultTimeout(8000);
  await next.open("/draw");
  await board.waitForSelector("#draw-dock-send-btn:enabled");
  // 导入提示说一句就走；没能导入的内容要弹窗说清楚
  await board.setInputFiles("#draw-import-svg-input", { name: "山.svg", mimeType: "image/svg+xml", buffer: Buffer.from(
    '<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="10mm" viewBox="0 0 20 10"><path d="M0 10L10 0L20 10" fill="none" stroke="#000"/><text>名</text></svg>') });
  await board.locator('[data-testid="app-dialog"]').getByText(/跳过文字 1 段/).waitFor();
  await board.click('[data-dialog-action="confirm"]');
  assert.equal(await board.innerText("#draw-status-text"), "已导入 山.svg");
  await board.locator("#draw-status-text").waitFor({ state: "detached", timeout: 8000 });
  await board.waitForSelector("#draw-dock-send-btn:enabled");
  const clear = async (action) => {
    await board.click("#draw-more");
    await board.click("#draw-clear-canvas");
    await board.click(`[data-dialog-action="${action}"]`);
  };
  await clear("cancel");
  assert.equal(await board.locator("#draw-undo-clear-chip").count(), 0);
  await clear("confirm");
  await board.click("#draw-undo-clear-chip");
  await board.getByText(/已恢复清空前的 2 个图形/).waitFor();
  await clear("confirm");
  await board.click("#draw-tool-shape");
  await board.click("#draw-tool-star");
  await board.locator("#draw-undo-clear-chip").waitFor({ state: "detached" });
  await board.click("#draw-more");
  await board.click("#draw-style");
  await board.getByRole("button", { name: /白色遮盖/ }).click();
  await board.locator("#draw-white-note").waitFor();
  await board.waitForFunction(() => JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}")
    .elements?.some((el) => !el.isDeleted && el.backgroundColor === "#ffffff"));
  await board.click("#draw-undo");
  await board.locator("#draw-white-note").waitFor({ state: "detached" });
  await board.waitForSelector("#draw-dock-send-btn:enabled");
  await deviceConnected(board);
  // 本页自己握过手才知道是不是 FluidNC，SD 卡选项才会出现
  await board.click("#draw-more");
  await board.click("#draw-dock-connection");
  await board.getByRole("button", { name: /连接设备|重新检测|握手探测|测试连接/ }).first().click();
  await board.click("#device-conn-close");
  await board.locator("#device-connection-modal").waitFor({ state: "detached" });
  let launches = 0;
  await next.context.route("**/api/workflow", (route) => {
    if (route.request().postDataJSON()?.action !== "confirm_send") return route.fallback();
    launches += 1;
    return route.abort("failed");
  });
  await board.click("#draw-dock-send-btn");
  const sd = board.locator("#draw-confirm-sd");
  assert.equal(await sd.isChecked(), false, "默认边传边刻");
  await sd.click();
  assert.equal((await board.innerText("#send-confirm-submit-btn")).trim(), "存到 SD 卡里刻");
  await sd.click();
  assert.equal((await board.innerText("#send-confirm-submit-btn")).trim(), "确认开刻");
  await board.click("#send-confirm-submit-btn");
  await board.locator("#draw-panel[data-panel=send]").waitFor();
  assert.match(await board.innerText("#draw-panel"), /状态未知/);
  assert.equal(await board.isDisabled("#draw-confirm-send-btn"), true);
  await board.click("#draw-cancel-job-btn");
  await board.click('[data-dialog-action="cancel"]');
  assert.equal(launches, 1);
  assert.equal(next.st.posts.some(({ body }) => body.action === "cancel" || body.action === "emergency_stop"), false);
  assert.deepEqual(next.st.errors, []);
  await next.context.close();
} finally {
  release?.();
  await context.close();
  await env.close();
}
