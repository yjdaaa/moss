import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { openTestEnv, registerFixtureMount } from "./_harness.mjs";

const externalUrl = process.env.FEEDBACK_TEST_URL;
const output = process.env.FEEDBACK_SCREENSHOT_DIR;
if (output) await mkdir(output, { recursive: true });
const { base, fixtureUrl, newPage, close } = await openTestEnv({
  ...(externalUrl ? { viteUrl: externalUrl } : {}),
});
try {
  for (const width of [1280, 390]) {
    const { context, page } = await newPage({ viewport: { width, height: 900 } });
    const errors = [];
    const calls = [];
    let entries = [];
    let adopted = false;
    page.on("pageerror", (error) => { errors.push(error.message); console.error(error.message); });
    page.on("requestfailed", (request) => console.error(request.url(), request.failure()?.errorText));
    page.on("dialog", (dialog) => dialog.accept());
    if (externalUrl) {
      await page.route("**/feedback-test", (route) => route.fulfill({
        contentType: "text/html", body: `<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1"><link rel="stylesheet" href="/src/ui/index.css"></head><body><div id="root"></div><script type="module">
          const React = (await import("/@id/react")).default;
          const {createRoot} = (await import("/@id/react-dom/client")).default;
          const {FeedbackPanel} = await import("/src/shared/workbench/FeedbackPanel.jsx");
          createRoot(document.getElementById("root")).render(React.createElement("main", {style:{maxWidth:640,padding:16,margin:"auto"}},
            React.createElement(FeedbackPanel,{workflowId:"wf-test",onAdopt:(workflow)=>{window.adopted=workflow;}})));
        </script></body></html>`,
      }));
    } else {
      await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
        const { FeedbackPanel } = await import("/src/shared/workbench/FeedbackPanel.jsx");
        createRoot(rootEl).render(React.createElement("main", { style: { maxWidth: 640, padding: 16, margin: "auto" } },
          React.createElement(FeedbackPanel, { workflowId: "wf-test", onAdopt: (workflow) => { window.adopted = workflow; } })));
      });
    }
    await page.route((url) => url.pathname.startsWith("/api/"), (route) => {
      const path = new URL(route.request().url()).pathname;
      const body = route.request().postDataJSON();
      calls.push({ path, body });
      let result;
      if (path === "/api/feedback/history") result = { feedback_history: entries };
      else if (path === "/api/feedback") {
        result = {
          feedback_id: "fb-1", workflow_id: "wf-test", feedback_text: body.feedback_text,
          feedback_type: "too_dark", source: "local_rules", fallback_reason: "未启用 OpenRouter Jev",
          original_params: { laser_max_power: 400, feed_rate: 1000, passes: 1, power_scale: 1000 },
          suggested_params: { laser_max_power: 340, feed_rate: 1150, passes: 1, power_scale: 1000 },
          adopted_params: null, can_adopt: true,
        };
        entries = [result];
      } else if (path === "/api/feedback/accept") {
        assert.equal(body.confirmed, true);
        assert.equal(body.feedback_id, "fb-1");
        result = { ...entries[0], adopted_params: entries[0].suggested_params, adopted_workflow_id: "wf-new" };
        entries = [result];
        adopted = true;
      } else if (path === "/api/workflow") {
        assert.equal(body.action, "status");
        result = { workflow_id: "wf-new", status: "preview_ready", artifacts: {} };
      } else throw new Error(`Unexpected API request: ${path}`);
      return route.fulfill({ contentType: "application/json", body: JSON.stringify({ success: true, result }) });
    });
    await page.goto(externalUrl ? `${base}/feedback-test` : fixtureUrl);
    const input = page.getByRole("textbox", { name: "加工效果反馈" });
    await input.fill("太焦了");
    await page.getByRole("button", { name: "提交反馈", exact: true }).click();
    await page.getByText("本地规则", { exact: false }).waitFor();
    assert.equal(adopted, false);
    if (output) await page.screenshot({ path: `${output}/feedback-${width}.png`, fullPage: true });
    await page.getByRole("button", { name: "采用并生成新预览", exact: true }).click();
    await page.waitForFunction(() => window.adopted?.workflow_id === "wf-new");
    assert.equal(adopted, true);
    await page.reload();
    await page.getByRole("button", { name: "打开已生成预览" }).waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
    assert.deepEqual(errors, []);
    assert.equal(calls.some((call) => call.body?.action === "confirm_send"), false);
    console.log(`PASS feedback UI ${width}px: submit, fallback, adopt, reload history, no send, no overflow`);
    await context.close();
  }
} finally {
  await close();
}
