// 手机与平板上，每种弹窗打开时急停都点得到，按下后等待确认的弹窗作废。
// Run: node tests/dialog-estop.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import { PHONES } from "./_appFixture.mjs";
import { env, runCases } from "./_dialogEstop.mjs";

try {
  const total = await runCases("local", ["small", "portrait", "landscape", "tablet"].map((name) => [name, PHONES[name]]));
  console.log(`DIALOG_ESTOP_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
