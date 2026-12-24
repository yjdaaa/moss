// 画板常驻、切页只是隐藏：画布自带的弹窗挂在 body 上，也要跟着隐藏，回来再显示。
// 「AI 生图」弹窗见 draw-ai-generate.browser.mjs；发送确认离开即作废，见 usability-layout.browser.mjs。
// Run: node tests/draw-overlay-visibility.browser.mjs   （在 frontend/ 下）
import assert from "node:assert/strict";
import { openTestPage, registerFixtureMount } from "./_harness.mjs";

const { page, fixtureUrl, close } = await openTestPage({ viewport: { width: 1280, height: 800 } });
try {
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const h = React.createElement;
    window.__clicks = 0;
    // Excalidraw 自带弹窗也是往 body 追加这样一个容器
    const own = document.createElement("div");
    own.className = "excalidraw excalidraw-modal-container";
    own.innerHTML = '<div class="Modal" style="position:fixed;inset:0;z-index:999">帮助</div>';
    document.body.appendChild(own);
    function Harness() {
      const [active, setActive] = React.useState(true);
      window.__setActive = setActive;
      return h("main", null,
        h("button", { id: "page-btn", onClick: () => { window.__clicks += 1; } }, "别的页面"),
        h("div", { id: "draw-keepalive", "aria-hidden": active ? undefined : true }));
    }
    createRoot(rootEl).render(h(Harness));
  });
  await page.goto(fixtureUrl, { waitUntil: "domcontentloaded" });
  const modal = page.locator(".excalidraw-modal-container .Modal");
  await modal.waitFor({ state: "visible" });

  await page.evaluate(() => window.__setActive(false));
  await modal.waitFor({ state: "hidden" });
  await page.locator("#page-btn").click({ timeout: 2_000 });
  assert.equal(await page.evaluate(() => window.__clicks), 1, "别的页面能正常点击");

  await page.evaluate(() => window.__setActive(true));
  await modal.waitFor({ state: "visible" });
  console.log("✓ 画布自带弹窗随画板隐藏与恢复");
} finally {
  await close();
}
