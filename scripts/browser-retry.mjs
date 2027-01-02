// 浏览器测试失败后能不能在 CI 上重跑一次（2027-01-02 用户确认）。安全相关的一次失败就拦，判断不了的也按不重跑处理。
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

/** 急停、开刻、审批与权限的专项文件，整个文件不重跑。 */
export const NO_RETRY_BROWSER_TESTS = new Set([
  // 急停
  "tests/dialog-estop.browser.mjs",
  "tests/dialog-estop-desktop.browser.mjs",
  "tests/dialog-estop-press.browser.mjs",
  "tests/emergency-bar.browser.mjs",
  "tests/twin-estop.browser.mjs",
  "tests/ui-base.browser.mjs",
  "tests/usability-layout.browser.mjs",
  "tests/workbench-layout.browser.mjs",
  // 开刻、任务控制与审批
  "tests/alerts.browser.mjs",
  "tests/job-dock.browser.mjs",
  "tests/run-capsule.browser.mjs",
  "tests/run-panel.browser.mjs",
  "tests/wired-flow.browser.mjs",
  // 权限、密钥与外部工具、家居控制
  "tests/ai-source-switch.browser.mjs",
  "tests/voice-camera-access.browser.mjs",
  "tests/voice-center-devices.browser.mjs",
  "tests/voice-device-allow.browser.mjs",
  "tests/voice-home.browser.mjs",
  "tests/voiceMcp.browser.mjs",
]);

const SAFETY_RE = /急停|停止机器|停止雕刻|\bstop_|0x18|e-?stop|emergency|出光|开刻|开始雕刻|发送到机器|confirm_send|isMotion|审批|批准|approv|权限|允许|permission|鉴权|未授权|unauthori[sz]ed|forbidden|\bauth|token|密钥|凭据|secret|credential|api[\s_-]?key|本机 ?agent/i;
const FRAME_RE = /(?:^|[/\\])frontend[/\\]tests[/\\]([\w.-]+\.mjs):(\d+)/gm;
const CONTEXT_LINES = 10;

// 单个测试文件最长跑 7 分钟。任务上限 20 分钟，装依赖约 2 分钟，留 1 分钟写标注和收尾。
export const BROWSER_RETRY_BUDGET_MS = 17 * 60_000;

/**
 * 不能重跑时返回原因，能重跑返回 null。
 * 断言信息常常只写“没等到某元素”，所以除了输出，还看堆栈指到的测试源码附近；超时没有堆栈，看整个文件。
 */
export function browserRetryBlock(rel, { output, timedOut, elapsedMs, timeoutMs }, { frontendDir }) {
  if (NO_RETRY_BROWSER_TESTS.has(rel)) return "急停、开刻、审批或权限专项";
  const word = SAFETY_RE.exec(output);
  if (word) return `失败输出涉及安全内容（${word[0]}）`;
  const read = (name) => {
    const path = join(frontendDir, "tests", name);
    return existsSync(path) ? readFileSync(path, "utf8") : null;
  };
  const sources = [];
  if (timedOut) sources.push(read(rel.slice("tests/".length)));
  else {
    for (const [, name, line] of output.matchAll(FRAME_RE)) {
      const at = Number(line) - 1;
      sources.push(read(name)?.split("\n").slice(Math.max(0, at - CONTEXT_LINES), at + CONTEXT_LINES + 1).join("\n") ?? null);
    }
  }
  if (sources.length === 0 || sources.includes(null)) return "从输出看不出失败位置，无法判断";
  const near = sources.map((text) => SAFETY_RE.exec(text)).find(Boolean);
  if (near) return `失败位置涉及安全内容（${near[0]}）`;
  if (elapsedMs + timeoutMs > BROWSER_RETRY_BUDGET_MS) return "剩余时间不够再跑一次";
  return null;
}
