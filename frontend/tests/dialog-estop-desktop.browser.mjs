// 电脑上每种弹窗打开时急停都点得到，按下后等待确认的弹窗作废。
// Run: node tests/dialog-estop-desktop.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import { env, runCases } from "./_dialogEstop.mjs";

try {
  const total = await runCases("desktop", [["1440x900", { width: 1440, height: 900 }], ["1280x760", { width: 1280, height: 760 }]]);
  console.log(`DIALOG_ESTOP_DESKTOP_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
