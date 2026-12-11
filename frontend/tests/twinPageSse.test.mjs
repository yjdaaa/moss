import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = readFileSync(new URL("../src/pages/TwinPage.jsx", import.meta.url), "utf8");

test("TwinPage SSE done 事件：作业未终态时转轮询，不再带着冻结的状态关流", () => {
  const onDone = source.match(/onDone:\s*\(data\)\s*=>\s*\{([\s\S]*?)\n {6}\},/);
  assert.ok(onDone, "应存在 onDone 处理");
  assert.match(onDone[1], /if \(!applyJobUpdate\(data\)\) startFallbackPoll\(\);/);
  // applyJobUpdate 只有终态且发送已结束才返回 true；running 仍为 true 时返回 false 才会触发兜底轮询
  assert.match(
    source,
    /return Boolean\(TERMINAL_STATUSES\.has\(wf\.status\) && !wf\.send_result\?\.running\);/,
  );
  // 兜底轮询会关闭 SSE 句柄并启动一次状态轮询，且只启动一次
  const fallback = source.match(/const startFallbackPoll = \(\) => \{([\s\S]*?)\n {4}\};/);
  assert.ok(fallback);
  assert.match(fallback[1], /if \(cancelled \|\| usingFallbackPoll\) return;/);
  assert.match(fallback[1], /void pollWorkflow\(\);/);
});
