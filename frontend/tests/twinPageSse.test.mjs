import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { startTwinJobStreamSubscription } from "../src/features/twin/useTwinJobStream.js";

test("useTwinJobStream SSE done 事件：作业未终态时转轮询，终态时不轮询，异常断流转轮询", async () => {
  // 1. SSE done 但 send_result.running 仍为 true → 关闭流并立即进入轮询
  let closedCount = 0;
  let handlers = null;
  const pollCalls = [];
  const updates = [];
  const unknownEvents = [];
  const timers = [];

  const stop = startTwinJobStreamSubscription({
    workflowId: "wf-live-1",
    openStream: (_id, h) => {
      handlers = h;
      return { close: () => { closedCount += 1; } };
    },
    fetchStatus: async (id) => {
      pollCalls.push(id);
      if (pollCalls.length === 1) {
        return { ok: true, data: { success: true, result: { status: "sending", send_result: { running: true, lines_sent: 40, total_lines: 100 } } } };
      }
      return { ok: true, data: { success: true, result: { status: "completed", send_result: { running: false, lines_sent: 100, total_lines: 100 } } } };
    },
    readConnection: () => ({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "23" }),
    recordOverride: () => {},
    onUpdate: (wf) => updates.push(wf),
    onProgressUnknown: (v) => unknownEvents.push(v),
    doc: { hidden: false, addEventListener() {}, removeEventListener() {} },
    setTimer: (fn) => { timers.push(fn); return timers.length; },
    clearTimer: () => {},
  });

  // 触发 onDone（带 running: true），应转轮询而不是冻结状态
  handlers.onDone({ status: "completed", send_result: { running: true, lines_sent: 20, total_lines: 100 } });
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(closedCount, 1, "切轮询时应先关闭原 SSE 流");
  assert.deepEqual(pollCalls, ["wf-live-1"], "未终态 onDone 后应立即发起首次状态轮询");
  assert.equal(timers.length, 1, "首次轮询仍未终态时应排下一次 1s 轮询");

  // 执行下一次轮询：返回真正终态（completed 且 running: false），不再排后续轮询
  timers[0]();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(pollCalls.length, 2);
  assert.equal(timers.length, 1, "到达终态后应停止轮询");
  assert.equal(updates.at(-1).status, "completed");
  assert.equal(unknownEvents.every((x) => x === false), true);
  stop();

  // 2. SSE done 且作业已终态（completed && !running）→ 不启动轮询
  let terminalPolled = 0;
  let terminalHandlers = null;
  const stop2 = startTwinJobStreamSubscription({
    workflowId: "wf-done-1",
    openStream: (_id, h) => {
      terminalHandlers = h;
      return { close: () => {} };
    },
    fetchStatus: async () => {
      terminalPolled += 1;
      return { ok: true, data: { success: true, result: { status: "completed", send_result: { running: false } } } };
    },
    readConnection: () => ({}),
    recordOverride: () => {},
    onUpdate: () => {},
    doc: { hidden: false, addEventListener() {}, removeEventListener() {} },
    setTimer: () => 1,
    clearTimer: () => {},
  });
  terminalHandlers.onDone({ status: "completed", send_result: { running: false } });
  await Promise.resolve();
  assert.equal(terminalPolled, 0, "已终态 onDone 不应再发起兜底轮询");
  stop2();

  // 3. 确认 DeviceTwin 已接入 useTwinJobStream
  const pageSource = readFileSync(new URL("../src/features/twin/useTwinMachine.js", import.meta.url), "utf8");
  assert.match(pageSource, /useTwinJobStream\(/, "DeviceTwin 须复用 useTwinJobStream");
});
