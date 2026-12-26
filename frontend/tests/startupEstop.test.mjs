// 还没连上机器时按急停（用户 2026-12-26 拍板“连上再发”）：把启动自动连接与顶栏急停两个真实 hook 接在一起跑，
// 只替换网络收发。B = 保存的地址，A = 另一台。
import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

const A = "192.0.2.1";
const B = "192.0.2.2";
const ok = (result, extra = {}) => ({ ok: true, status: 200, data: { success: true, result, ...extra } });
const refused = (message = "设备连接失败") => ({ ok: false, status: 400, data: { success: false, result: message } });
const handshake = (connected) => ok({ network_connected: connected, summary: connected ? "已连接" : "连不上" });
const connectedTo = (host) => ({ connected: true, checkedAt: Date.now(), targetKey: `network:${host}:23` });

function deferred() {
  let resolve;
  const promise = new Promise((r) => { resolve = r; });
  return { promise, resolve };
}

/** `estop(body, n)` 答第 n 次急停请求；`check()` 答启动自动连接的握手。 */
async function rig(run, { estop = () => ok("急停 0x18 已写出"), check = () => new Promise(() => {}), jobs = [], probeDelayMs = 5 } = {}) {
  const [{ useConnectionLifecycle }, { useGlobalEstop }, { usePageEmergencyStop }, connection] = await Promise.all([
    ssrLoadModule("/src/app/useConnectionLifecycle.js"),
    ssrLoadModule("/src/app/useGlobalEstop.js"),
    ssrLoadModule("/src/usePageEstop.js"),
    ssrLoadModule("/src/deviceConnection.js"),
  ]);
  await withMockBrowser({}, async ({ win }) => {
    // 与连接面板改地址一样：写存储并广播给已挂载的界面
    const save = (host) => {
      const form = { connection_mode: "network", port: "", baudrate: "115200", network_host: host, network_telnet_port: "23" };
      connection.writeUnifiedConnection(form);
      win.dispatchEvent(new CustomEvent(connection.DEVICE_CONNECTION_EVENT, { detail: form }));
    };
    save(B);
    const statusRef = { current: { connected: false, summary: "未连接" } };
    const sent = [];
    const shown = [];
    let checks = 0;
    let runs = 0;
    const host = createHookHost(() => {
      const lifecycle = useConnectionLifecycle({
        connectionStatusRef: statusRef,
        setConnectionStatus: (next) => setStatus(next),
        canEditOperatorSettingsRef: { current: true },
        probeDelayMs,
        postJsonFn: async (path) => {
          if (path !== "/api/connection/check") return ok({});
          checks += 1;
          return check();
        },
      });
      const estopHook = useGlobalEstop({
        connectionStatusRef: statusRef,
        trackFn: (fn) => fn(),
        beginRunFn: () => ++runs,
        showResultFn: async (message, options) => { shown.push({ message, ...options }); },
        getTargetsFn: async () => ok({ jobs }),
        sendStopFn: async (_path, body) => {
          sent.push(body);
          return estop(body, sent.length);
        },
        notifyPageFn: () => false,
      });
      return { ...lifecycle, ...estopHook };
    });
    function setStatus(next) {
      statusRef.current = typeof next === "function" ? next(statusRef.current) : next;
      host.rerender();
    }
    try {
      host.render({});
      await run({
        press: () => host.current().press(),
        lifecycle: () => host.current(),
        hosts: () => sent.map((body) => body.host ?? "未指明"),
        sent, shown, save, setStatus, usePageEmergencyStop,
        checks: () => checks,
        finals: () => shown.filter((item) => !item.interim),
      });
    } finally {
      host.unmount();
    }
  });
}

test("刚打开就按急停：不等 600 毫秒也不等握手，立刻发给启动要连的那台", async () => {
  await rig(async ({ press, hosts, sent, checks, finals }) => {
    press();
    await flushTick(5);
    assert.equal(checks(), 0, "按下时还没开始自动连接");
    assert.deepEqual(hosts(), [B], "只发一次，也不另发不带目标的急停");
    assert.equal(sent[0].startup_target, true, "后端要能认出这是启动地址，已连着别的机器时让位");
    assert.equal(finals().length, 1);
    assert.equal(finals()[0].title, "已发送急停");
    assert.match(finals()[0].message, /192\.0\.2\.2:23/, "提示写明是哪台");
  }, { probeDelayMs: 600 });
});

test("握手一直没回来时按急停能发到", async () => {
  await rig(async ({ press, hosts, checks }) => {
    await flushTick(20);
    assert.equal(checks(), 1, "握手已发出、没有回音");
    press();
    await flushTick(5);
    assert.deepEqual(hosts(), [B]);
  });
});

test("直发没成、自动连接随后连上：恰好补发一次，之后不再发", async () => {
  const pending = deferred();
  await rig(async ({ press, hosts, shown, finals, setStatus }) => {
    press();
    await flushTick(30);
    assert.deepEqual(hosts(), [B]);
    assert.equal(shown.at(-1).interim, true);
    assert.match(shown.at(-1).message, /没连上 192\.0\.2\.2:23，急停还没有发出去/);
    pending.resolve(handshake(true));
    await flushTick(20);
    assert.deepEqual(hosts(), [B, B], "连上就补发，只补一次");
    assert.deepEqual(finals().map((item) => item.title), ["已发送急停"]);
    setStatus({ connected: false, summary: "未连接" });
    setStatus(connectedTo(B));
    await flushTick(20);
    assert.deepEqual(hosts(), [B, B], "再连上也不会再发");
  }, { estop: (_body, n) => (n === 1 ? refused() : ok("急停 0x18 已写出")), check: () => pending.promise });
});

test("连按两次都没成：自动连接连上后仍只补发一次", async () => {
  const pending = deferred();
  await rig(async ({ press, hosts, finals }) => {
    press();
    press();
    await flushTick(30);
    assert.deepEqual(hosts(), [B, B], "每按一次都立刻发");
    pending.resolve(handshake(true));
    await flushTick(20);
    assert.deepEqual(hosts(), [B, B, B]);
    assert.equal(finals().length, 1);
  }, { estop: (_body, n) => (n <= 2 ? refused() : ok("急停 0x18 已写出")), check: () => pending.promise });
});

test("自动连接也失败：明说没发出去并请按实体急停，以后手动连上不会自动急停", async () => {
  await rig(async ({ press, hosts, finals, setStatus }) => {
    press();
    await flushTick(40);
    assert.deepEqual(hosts(), [B]);
    assert.equal(finals().length, 1);
    assert.match(finals()[0].message, /^没连上 192\.0\.2\.2:23，急停没有发出去，请按机器上的实体急停/);
    assert.equal(finals()[0].tone, "error");
    setStatus(connectedTo(B));
    await flushTick(20);
    assert.deepEqual(hosts(), [B], "手动连上后绝不能因为早先按过而急停");
  }, { estop: () => refused(), check: () => handshake(false) });
});

test("等自动连接时用户先手动连上或打开连接面板：这次按下作废，晚到的握手也不补发", async () => {
  for (const action of ["manual", "panel", "manual_failed"]) {
    const pending = deferred();
    await rig(async ({ press, hosts, finals, setStatus, lifecycle }) => {
      press();
      await flushTick(30);
      if (action === "manual") setStatus(connectedTo(B));
      else if (action === "panel") lifecycle().cancelStartupProbe();
      else setStatus({ connected: false, checkedAt: Date.now(), summary: "手动连接失败" });
      pending.resolve(handshake(true));
      await flushTick(20);
      setStatus(connectedTo(B));
      await flushTick(20);
      assert.deepEqual(hosts(), [B], action);
      assert.match(finals().at(-1).message, /急停没有发出去/, action);
    }, { estop: () => refused(), check: () => pending.promise });
  }
});

test("已连着 A、保存的是 B：只发 A", async () => {
  await rig(async ({ press, hosts, sent, setStatus }) => {
    setStatus(connectedTo(A));
    press();
    await flushTick(20);
    assert.deepEqual(hosts(), [A]);
    assert.equal(sent[0].startup_target, undefined);
  });
});

test("界面还不知道连着 A：后端改发给 A 时提示写 A；A 没停住也不拿 B 补发", async () => {
  await rig(async ({ press, finals }) => {
    press();
    await flushTick(20);
    assert.match(finals()[0].message, /192\.0\.2\.1:23/);
    assert.doesNotMatch(finals()[0].message, /192\.0\.2\.2/);
    assert.equal(finals()[0].target, "tcp:192.0.2.1:23");
  }, { estop: () => ok("急停 0x18 已写出", { target: `${A}:23` }) });
  await rig(async ({ press, hosts, finals }) => {
    press();
    await flushTick(40);
    assert.equal(hosts().length, 1);
    assert.match(finals()[0].message, /没连上 192\.0\.2\.1:23/);
  }, {
    estop: () => ({ ...refused(), data: { success: false, result: "设备连接失败", target: `${A}:23` } }),
    check: () => handshake(true),
  });
});

test("用户断开后按急停：不按保存的地址发", async () => {
  await rig(async ({ press, hosts, setStatus }) => {
    setStatus(connectedTo(B));
    setStatus({ connected: false, summary: "已手动断开连接" });
    press();
    await flushTick(20);
    assert.deepEqual(hosts(), ["未指明"], "仍按原规则发一次不带目标的急停，由后端决定");
  });
});

test("改过地址后按急停：新旧地址都不发，改回去也一样", async () => {
  await rig(async ({ press, hosts, save }) => {
    save("192.0.2.3");
    await flushTick(5);
    press();
    await flushTick(20);
    save(B);
    await flushTick(5);
    press();
    await flushTick(20);
    assert.deepEqual(hosts(), ["未指明", "未指明"]);
  });
});

test("启动要连的那台上有登记任务：停下只报一次", async () => {
  await rig(async ({ press, finals }) => {
    press();
    await flushTick(20);
    assert.deepEqual(finals().map((item) => item.title), ["已发送急停"]);
  }, { jobs: [{ job_id: "wf-1", state: "running", target: `${B}:23` }] });
});

test("别的机器上有任务：两台都停，各报各的", async () => {
  await rig(async ({ press, hosts, finals }) => {
    press();
    await flushTick(20);
    assert.deepEqual(hosts().sort(), [A, B]);
    assert.equal(finals().length, 2);
  }, { jobs: [{ job_id: "wf-1", state: "running", target: `${A}:23` }] });
});

test("页面里的急停按钮同样走连上再发", async () => {
  await rig(async ({ usePageEmergencyStop }) => {
    const bodies = [];
    const originalFetch = globalThis.fetch;
    globalThis.fetch = async (_url, init) => {
      bodies.push(JSON.parse(init.body));
      return new Response(JSON.stringify({ success: true, result: "急停 0x18 已写出" }), {
        status: 200, headers: { "Content-Type": "application/json" },
      });
    };
    const page = createHookHost(() => usePageEmergencyStop(() => [], () => {}));
    try {
      page.render({});
      const outcome = await page.current()();
      assert.equal(outcome.kind, "sent");
      assert.deepEqual(bodies.map((body) => [body.host, body.startup_target]), [[B, true]]);
    } finally {
      page.unmount();
      globalThis.fetch = originalFetch;
    }
  }, { probeDelayMs: 600 });
});
