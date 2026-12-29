// 急停按下过程（触屏、下拉菜单、多指）与结果提示，按下后不再继续发送，以及八种窗口尺寸下每个页面的急停都没被盖住。
// Run: node tests/dialog-estop-press.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { PHONES, openApp } from "./_appFixture.mjs";
import {
  allTabsAndViewportsEstopReachable,
  calculate,
  connectedDeviceStopsAtOnce,
  dialog,
  dropdownCoversEstop,
  env,
  estopResultsSurviveAnotherPress,
  isEstop,
  isMotion,
  noStaleWaitingNotice,
  pressWhileStoppingJobIsResent,
  resumeHandshake,
  secondFingerDoesNotCancel,
  styleOnlyOverlay,
  topbarEstopByTouch,
  unknownTargetWarnsImmediately,
} from "./_dialogEstop.mjs";

async function unregisteredOverlay() {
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
}

async function sendHandshake() {
  // 已点确认、正在自动握手时按急停：握手成功后也不得接着发送
  let releaseProbe;
  const probe = new Promise((resolve) => { releaseProbe = resolve; });
  let holding = false;
  const late = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 }, connected: true,
    handler: async (p) => {
      if (holding && p === "/api/system/info") return {
        launch_generation: "a".repeat(32), mcp: { connected: false }, active_job_count: 0,
        laser_engrave_route: "vector", laser_text_origin: "center", machine_profiles: { targets: {} },
        laser_connected: false, laser_disconnect_at_ms: Date.now(),
      };
      if (p !== "/api/connection/check") return null;
      if (!holding) return null;
      await probe;
      holding = false;
      late.st.connected = true;
      return { connected: true, network_connected: true, summary: "控制器已连接", machine_limits: {}, features: {}, capabilities: {} };
    },
  });
  await late.open("/?p=workbench&tool=text");
  await calculate(late.page);
  await late.page.getByTestId("make-primary-btn").click();
  await dialog(late.page).waitFor();
  late.st.connected = false;
  holding = true;
  await late.page.locator("#nav-hardware-status", { hasText: "未连接" }).waitFor();
  const before = late.st.posts.length;
  const checking = late.page.waitForRequest("**/api/connection/check", { timeout: 3000 });
  await dialog(late.page).locator('[data-dialog-action="confirm"]').click();
  await checking;
  assert.ok(late.st.posts.slice(before).some((post) => post.path === "/api/connection/check"), "确认后正在自动握手");
  await late.page.locator("#nav-estop").click();
  releaseProbe();
  await late.page.waitForTimeout(700);
  assert.deepEqual(late.st.posts.filter(isMotion), [], "握手期间按过急停，不再继续发送");
  await late.context.close();
}

try {
  await allTabsAndViewportsEstopReachable();
  await Promise.all([dropdownCoversEstop("mouse"), dropdownCoversEstop("touch"), estopResultsSurviveAnotherPress(), unregisteredOverlay()]);
  await Promise.all([resumeHandshake(), pressWhileStoppingJobIsResent(), sendHandshake()]);
  await Promise.all([secondFingerDoesNotCancel(), topbarEstopByTouch(), noStaleWaitingNotice(), connectedDeviceStopsAtOnce()]);
  // styleOnlyOverlay（2 秒 rAF 帧率与节流测量）和 unknownTargetWarnsImmediately（1500ms 墙钟安全断言）
  // 均依赖独立帧/计时器，单独执行避免同进程多路应用初始化抢占自身计时器
  await styleOnlyOverlay();
  await unknownTargetWarnsImmediately();
  console.log("DIALOG_ESTOP_PRESS_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
