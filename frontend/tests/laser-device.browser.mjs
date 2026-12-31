import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const shots = process.env.MOSS_LASER_SHOT_DIR;
if (shots) mkdirSync(shots, { recursive: true });
const env = await openAppEnv();
try {
  for (const phone of [false, true]) {
    for (const theme of ["light", "dark"]) {
      const viewport = phone ? { width: 390, height: 844 } : { width: 1440, height: 900 };
      const { page, open, context, st } = await openApp(env, {
        viewport, theme, kind: phone ? "remote" : "desktop",
        live: { state: "Idle", wpos: [12, 34, 0], raw: "<Idle|WPos:12,34,0>" },
      });
      const capture = async (name) => {
        await page.evaluate(() => document.fonts.ready);
        assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), theme);
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
        assert.equal(await page.evaluate(() => {
          const el = document.querySelector('[role="dialog"]') || document.querySelector('[data-page="laser"]');
          return el.scrollWidth > el.clientWidth + 1;
        }), false);
        await page.locator("#nav-estop").click({ trial: true });
        if (shots) await page.screenshot({
          path: path.join(shots, `${name}-${phone ? "phone" : "desktop"}-${theme}.png`), animations: "disabled",
        });
      };
      try {
        await open("/device/laser");
        await page.getByRole("button", { name: "断开", exact: true }).waitFor();
        await page.getByRole("button", { name: /能刻多大.*200 × 200 mm/ }).waitFor();
        await capture("laser");
        await page.locator("#laser-open-jog").click();
        await page.locator("#laser-jog-x-plus:enabled").waitFor();
        await capture("jog");
        const actions = () => st.posts.filter((p) => p.path === "/api/safe-action");
        const jog = page.locator("#laser-jog");
        for (const id of ["home", "unlock", "set-origin", "return-origin"]) {
          await jog.locator(`#laser-jog-${id}`).click();
          const dialog = page.getByTestId("app-dialog");
          await dialog.waitFor();
          await page.keyboard.press("Escape");
          await dialog.waitFor({ state: "detached" });
        }
        assert.equal(actions().length, 0);
        await jog.getByRole("radio", { name: "5", exact: true }).click();
        await jog.getByRole("button", { name: /向右 5 mm/ }).click();
        await page.locator("#laser-jog-x-plus:enabled").waitFor();
        assert.equal(actions().length, 1);
        const { action, confirmed, x, y, feed_rate } = actions()[0].body;
        assert.deepEqual({ action, confirmed, x, y, feed_rate }, { action: "relative_move", confirmed: true, x: 5, y: 0, feed_rate: 1000 });
        await page.keyboard.press("Escape");
        await page.getByRole("button", { name: "连接设置", exact: true }).click();
        await page.locator("#conn-network-host").waitFor();
        await capture("connect");
        assert.equal(st.posts.some(({ path: p }) => p === "/api/ui/discover-controllers"), false);
        await page.keyboard.press("Escape");
        await page.getByRole("button", { name: /发送记录和 G 码/ }).click();
        await page.getByRole("radio", { name: "小智网关" }).click();
        await page.getByText("发送门禁（固定规则）").waitFor();
        assert.deepEqual(st.errors, []);
      } finally {
        await context.close();
      }
    }
  }
  const framing = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 },
    handler: (p) => p === "/api/device/framing"
      ? { httpStatus: 202, body: { success: true, result: { status: "approval_required" } } }
      : null,
  });
  try {
    const { page, st, open } = framing;
    const frames = () => st.posts.filter((p) => p.path === "/api/device/framing");
    const dialog = page.getByTestId("app-dialog");
    await open("/device/laser");
    await page.getByRole("button", { name: /打开当前作品/ }).click();
    await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
    await page.keyboard.press("Escape");
    await page.getByTestId("make-sheet").waitFor({ state: "detached" });
    const frame = page.locator("#laser-frame").filter({ hasText: "走边框" });
    await frame.click();
    assert.match(await dialog.innerText(), /激光不亮/, "走边框确认框必须明确提示激光不亮");
    await dialog.locator('[data-dialog-action="cancel"]').click();
    assert.equal(frames().length, 0);
    await frame.click();
    await dialog.locator('[data-dialog-action="confirm"]').click();
    await dialog.filter({ hasText: "等待桌面审批" }).waitFor();
    assert.equal(frames().length, 1);
    assert.equal(frames()[0].body.power, 0);
    assert.equal(st.posts.some((p) => ["confirm_send", "resume"].includes(p.body.action)), false);
    assert.deepEqual(st.errors, []);
  } finally {
    await framing.context.close();
  }
  const offline = await openApp(env, {
    kind: "desktop", viewport: { width: 1440, height: 900 }, connected: false,
    handler: (p) => p === "/api/connection/check" ? { connected: false, summary: "未连接" } : null,
  });
  try {
    const { page, open, st } = offline;
    await open("/device/laser");
    await page.getByRole("button", { name: /能刻多大.*未知/ }).waitFor();
    await page.getByRole("button", { name: /气泵.*未知/ }).waitFor();
    await page.locator("#laser-open-jog").click();
    await page.locator("#laser-jog-x-plus:disabled").waitFor();
    await page.keyboard.press("Escape");
    await page.locator("#laser-quick-connect").click();
    await page.getByTestId("app-dialog").filter({ hasText: "连接设备未成功" }).waitFor();
    assert.equal(st.posts.some((p) => p.path === "/api/safe-action"), false);
    assert.deepEqual(st.errors, []);
  } finally {
    await offline.context.close();
  }
  console.log("LASER_DEVICE_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
