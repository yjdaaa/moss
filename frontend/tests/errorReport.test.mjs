import test from "node:test";
import assert from "node:assert/strict";
import {
  createErrorReporter,
  formatCompactStack,
  installErrorReporter,
  reportBoundaryError,
  sanitizeRoute,
} from "../src/shared/lib/errorReport.js";

function makeFakeWindow({ withTauri = true, pathname = "/voice", hash = "#diag?token=secret" } = {}) {
  const listeners = new Map();
  const calls = [];
  const win = {
    location: { pathname, hash, search: "?api_key=sk-123" },
    addEventListener(type, fn) {
      listeners.set(type, [...(listeners.get(type) || []), fn]);
    },
    removeEventListener(type, fn) {
      listeners.set(type, (listeners.get(type) || []).filter((h) => h !== fn));
    },
    dispatch(type, event) {
      for (const fn of listeners.get(type) || []) fn(event);
    },
  };
  if (withTauri) {
    win.__TAURI__ = {
      core: {
        invoke(command, args) {
          calls.push({ command, args });
          return Promise.resolve();
        },
      },
    };
  }
  return { win, calls, listeners };
}

test("sanitizeRoute 与 formatCompactStack 去掉查询参数并限制 10 帧精简位置", () => {
  assert.equal(sanitizeRoute({ pathname: "/voice", hash: "#tab?token=abc" }), "/voice#tab");

  const stack = Array.from({ length: 14 }, (_, i) => `    at fn${i} (http://127.0.0.1:8765/assets/mod${i}.js?v=1:${i + 10}:${i + 1})`).join("\n");
  const compact = formatCompactStack(stack);
  const frames = compact.split(" <- ");
  assert.equal(frames.length, 10);
  assert.equal(frames[0], "mod0.js:10:1");
  assert.equal(frames[9], "mod9.js:19:10");
  assert.ok(!compact.includes("127.0.0.1"));
  assert.ok(!compact.includes("?v=1"));
});

test("非 Tauri 环境静默不挂载、不上报", () => {
  const { win, calls, listeners } = makeFakeWindow({ withTauri: false });
  const uninstall = installErrorReporter(win);
  assert.equal(listeners.size, 0);
  assert.equal(reportBoundaryError(new Error("boom"), win), false);
  assert.equal(calls.length, 0);
  uninstall();
});

test("截断 300 字、60 秒去重、每分钟 10 条限流与自防递归", () => {
  let clock = 100_000;
  const { win, calls } = makeFakeWindow();
  const reporter = createErrorReporter(win, { now: () => clock });

  // 1) 超长消息截断到 300 字并去掉路由查询参数
  const longMsg = "错".repeat(450);
  const err = new TypeError(longMsg);
  err.stack = "TypeError: boom\n    at render (http://127.0.0.1:8765/assets/app.js:42:9)";
  reporter.handleWindowError({ error: err, message: longMsg });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, "report_frontend_error");
  const payload = calls[0].args.payload;
  assert.equal(payload.kind, "error");
  assert.equal(payload.name, "TypeError");
  assert.equal(payload.route, "/voice#diag");
  assert.ok(payload.message.length <= 301 && payload.message.endsWith("…"));
  assert.equal(payload.stack, "app.js:42:9");

  // 2) 60 秒内相同错误去重，超过 60 秒重新放行
  clock += 10_000;
  reporter.handleWindowError({ error: err, message: longMsg });
  assert.equal(calls.length, 1);
  clock += 61_000;
  reporter.handleWindowError({ error: err, message: longMsg });
  assert.equal(calls.length, 2);

  // 3) 同一分钟窗口内最多 10 条（刚才那条占了第 1 条，再发 12 条不同错误只放行 9 条）
  for (let i = 0; i < 12; i += 1) {
    reporter.handleUnhandledRejection({ reason: new Error(`unique-${i}`) });
  }
  assert.equal(calls.length, 11);

  // 4) 来自 errorReport.js 自身的异常忽略，防止死循环
  clock += 61_000;
  const selfErr = new Error("reporter bug");
  selfErr.stack = "Error: reporter bug\n    at send (http://127.0.0.1:8765/src/errorReport.js:12:3)";
  reporter.handleWindowError({ error: selfErr, filename: "errorReport.js" });
  assert.equal(calls.length, 11);

  // 5) VoiceErrorBoundary 仅上报 {kind: "boundary", name}，绝不附带 message/stack
  const secretErr = new RangeError("secret-token=abc");
  secretErr.stack = "RangeError: secret\n    at VoicePage.jsx:9:1";
  assert.equal(reporter.reportBoundary(secretErr), true);
  assert.equal(calls.length, 12);
  assert.deepEqual(calls[11].args.payload, { kind: "boundary", name: "RangeError" });
});
