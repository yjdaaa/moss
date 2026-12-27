import test from "node:test";
import assert from "node:assert/strict";
import {
  JOB_WAKEUP_EVENT,
  DEFAULT_READ_TIMEOUT_MS,
  fetchPreviewBlobUrl,
  fetchPreviewText,
  getJson,
  postJson,
  previewResourcePath,
} from "../src/api/client.js";
import { ESTOP_SEND_TIMEOUT_MS } from "../src/shared/job/globalEstop.js";

function withFetch(impl, run) {
  const original = globalThis.fetch;
  globalThis.fetch = impl;
  return Promise.resolve().then(run).finally(() => { globalThis.fetch = original; });
}

function hangingFetch(seen) {
  return (url, init = {}) => new Promise((_, reject) => {
    seen.push({ url, init });
    init.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
  });
}

test("getJson/postJson：传 timeoutMs 时挂起的请求到点中止并如实报告超时", async () => {
  const seen = [];
  await withFetch(hangingFetch(seen), async () => {
    const started = Date.now();
    const got = await getJson("/api/jobs/stop-targets", { timeoutMs: 30 });
    assert.equal(got.ok, false);
    assert.equal(got.timedOut, true);
    assert.match(got.data.result, /超时/);
    const posted = await postJson("/api/safe-action", { action: "emergency_stop", confirmed: true }, { timeoutMs: 30 });
    assert.equal(posted.ok, false);
    assert.equal(posted.timedOut, true);
    assert.ok(Date.now() - started < 2000, "超时必须有界");
  });
  assert.equal(seen[1].init.method, "POST");
  assert.equal(seen[1].init.body, JSON.stringify({ action: "emergency_stop", confirmed: true }));
});

test("getJson/postJson：传 timeoutMs 时响应头已返回但读取正文超时，仍按超时报告而非响应解析失败", async () => {
  await withFetch(async (_url, init = {}) => ({
    status: 200,
    ok: true,
    json: () => new Promise((_, reject) => {
      init.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
    }),
  }), async () => {
    const res = await postJson("/api/safe-action", { action: "emergency_stop", confirmed: true }, { timeoutMs: 30 });
    assert.equal(res.ok, false);
    assert.equal(res.timedOut, true);
    assert.match(res.data.result, /超时/);
    assert.doesNotMatch(res.data.result, /响应解析失败/);
  });
});

test("getJson/postJson：不传 timeoutMs 时行为不变（无超时信号），并保留调用方 signal 的中止", async () => {
  const seen = [];
  await withFetch(async (url, init = {}) => {
    seen.push(init);
    return new Response(JSON.stringify({ success: true, result: "ok" }), { status: 200 });
  }, async () => {
    const res = await getJson("/api/system/info");
    assert.deepEqual(res, { status: 200, ok: true, data: { success: true, result: "ok" } });
  });
  assert.equal(seen[0].signal, undefined);

  const controller = new AbortController();
  await withFetch(hangingFetch([]), async () => {
    const pending = postJson("/api/workflow", {}, { signal: controller.signal, timeoutMs: 5000 });
    controller.abort();
    const res = await pending;
    assert.equal(res.ok, false);
    assert.equal(res.timedOut, undefined, "调用方主动中止不算超时");
    assert.match(res.data.result, /网络连接失败/);
  });
});

test("fetchPreviewText：非 2xx 不把错误页当正文；成功时返回文本；统一拼 /preview?path=", async () => {
  assert.equal(previewResourcePath("a b.gcode"), "/preview?path=a%20b.gcode");
  assert.equal(previewResourcePath("/preview?path=x"), "/preview?path=x");
  const urls = [];
  await withFetch(async (url) => {
    urls.push(url);
    return url.includes("missing")
      ? new Response("<html>404 Not Found</html>", { status: 404 })
      : new Response("G0 X0 Y0\nG1 X1 S10\n", { status: 200 });
  }, async () => {
    const missing = await fetchPreviewText("missing.gcode");
    assert.equal(missing.ok, false);
    assert.equal(missing.text, "");
    assert.match(missing.error, /404/);
    const ok = await fetchPreviewText("job.gcode");
    assert.equal(ok.ok, true);
    assert.equal(ok.text, "G0 X0 Y0\nG1 X1 S10\n");
  });
  assert.deepEqual(urls, ["/preview?path=missing.gcode", "/preview?path=job.gcode"]);
  assert.equal((await fetchPreviewText("")).ok, false);
});

test("急停请求第一个发出去：发之前不广播刷新，免得查询先占住连接；其他设备动作照旧先广播", async () => {
  const originalWindow = globalThis.window;
  const order = [];
  globalThis.window = new EventTarget();
  globalThis.window.addEventListener(JOB_WAKEUP_EVENT, () => order.push("刷新"));
  try {
    await withFetch(async (_url, init) => {
      order.push(JSON.parse(init.body).action);
      return new Response(JSON.stringify({ success: true }), { status: 200 });
    }, async () => {
      await postJson("/api/safe-action", { action: "emergency_stop", confirmed: true });
      assert.deepEqual(order.splice(0), ["emergency_stop", "刷新"]);
      await postJson("/api/safe-action", { action: "home", confirmed: true });
      assert.deepEqual(order, ["刷新", "home", "刷新"]);
    });
  } finally {
    globalThis.window = originalWindow;
  }
});

test("急停发送要等得比后端久（后端最多 10 秒），又比普通查询短", () => {
  assert.ok(ESTOP_SEND_TIMEOUT_MS > 10_000);
  assert.ok(ESTOP_SEND_TIMEOUT_MS < DEFAULT_READ_TIMEOUT_MS);
  assert.equal(DEFAULT_READ_TIMEOUT_MS, 15_000);
});

test("fetchPreviewText/fetchPreviewBlobUrl 支持有界超时", async () => {
  await withFetch(hangingFetch([]), async () => {
    const started = Date.now();
    const textRes = await fetchPreviewText("slow.gcode", { timeoutMs: 25 });
    assert.equal(textRes.ok, false);
    assert.equal(textRes.timedOut, true);
    assert.match(textRes.error, /超时/);
    const blobUrl = await fetchPreviewBlobUrl("slow.png", { timeoutMs: 25 });
    assert.equal(blobUrl, "");
    assert.ok(Date.now() - started < 2000, "预览资源请求超时必须有界");
  });
});

/** 后端已经处理了请求，但回包正文没收全。 */
function brokenReply(status, error) {
  return async () => ({ status, ok: status >= 200 && status < 300, json: async () => { throw error; } });
}

test("【安全】成功响应的正文断在半路：按没有回音处理，不能当成发送失败", async (t) => {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  for (const error of [new TypeError("network error"), new SyntaxError("Unexpected end of JSON input")]) {
    globalThis.fetch = brokenReply(200, error);
    const res = await postJson("/api/workflow", { action: "confirm_send", workflow_id: "wf-1" });
    assert.equal(res.status, 0, "status 0 才会进入“结果未知”跟踪");
    assert.equal(res.ok, false);
    assert.equal(res.data.success, false);
    assert.equal((await getJson("/api/health")).status, 0);
  }
});

test("错误响应没有 JSON 正文时，仍按该状态码报失败", async (t) => {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  globalThis.fetch = brokenReply(502, new SyntaxError("Unexpected token <"));
  const res = await postJson("/api/workflow", { action: "status" });
  assert.equal(res.status, 502);
  assert.match(res.data.result, /502/);
});
