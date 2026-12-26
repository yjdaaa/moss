// 电脑上每种弹窗打开时急停都点得到；八种窗口尺寸下每个页面的急停都没被盖住。
// Run: node tests/dialog-estop-desktop.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import { allTabsAndViewportsEstopReachable, env, runCases } from "./_dialogEstop.mjs";

try {
  const total = await runCases("desktop", [["1440x900", { width: 1440, height: 900 }], ["1280x760", { width: 1280, height: 760 }]]);
  if (!process.env.CASE) await allTabsAndViewportsEstopReachable();
  console.log(`DIALOG_ESTOP_DESKTOP_BROWSER_TEST=PASS scenes=${total}`);
} finally {
  await env.close();
}
