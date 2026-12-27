// 急停的界面侧（用户 2026-12-26 拍板）：按下立刻发一次请求，停哪几台由后端决定，界面只展示逐台结果并作废弹窗。
// 用的是真实的急停入口、弹窗队列和启动自动连接，只替换网络收发。A 是另一台，B 是保存的地址。
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

const A = "192.0.2.1:23";
const B = "192.0.2.2:23";
const PLAIN = { action: "emergency_stop", confirmed: true };
const CANDIDATE_B = { connection_mode: "network", host: "192.0.2.2", telnet_port: 23 };
const machine = (target, sent) => ({
  target,
  sent,
  message: sent ? `急停 0x18 已发送到 ${target}` : `设备连接失败 (${target}): 超时`,
});
/** 打开多久每次都不同，核对它是合理的毫秒数后去掉，其余逐字比较。 */
const withoutAge = (body) => {
  if (!body.startup_candidate) return body;
  const { opened_ms_ago: age, ...candidate } = body.startup_candidate;
  assert.ok(Number.isInteger(age) && age >= 0 && age < 60_000, `opened_ms_ago=${age}`);
  return { ...body, startup_candidate: candidate };
};
const reply = (...targets) => {
  const success = targets.every((item) => item.sent);
  const result = targets.map((item) => item.message).join("；");
  return { ok: success, status: success ? 200 : 400, data: { success, result, targets } };
};

/** `estop(body, n)` 答第 n 次急停；`check()` 答启动自动连接的握手。 */
async function rig(run, { estop = () => reply(machine(A, true)), check = () => new Promise(() => {}), remember = true } = {}) {
  const [{ useConnectionLifecycle }, { pressEstop }, connection, dialogs, { rememberStartupAddress }] = await Promise.all([
    ssrLoadModule("/src/app/useConnectionLifecycle.js"),
    ssrLoadModule("/src/shared/job/usePageEstop.js"),
    ssrLoadModule("/src/shared/device/deviceConnection.js"),
    ssrLoadModule("/src/ui/appDialog.js"),
    ssrLoadModule("/src/shared/job/globalEstop.js"),
  ]);
  await withMockBrowser({}, async ({ win }) => {
    const save = (host) => {
      const form = { connection_mode: "network", port: "", baudrate: "115200", network_host: host, network_telnet_port: "23" };
      connection.writeUnifiedConnection(form);
      win.dispatchEvent(new CustomEvent(connection.DEVICE_CONNECTION_EVENT, { detail: form }));
    };
    save(remember ? "192.0.2.2" : "");
    rememberStartupAddress({ connection_mode: "network", network_host: "" });
    dialogs.resetDialogs();
    const unsubscribe = dialogs.subscribe(() => {});
    const statusRef = { current: { connected: false } };
    const sent = [];
    const paths = [];
    const host = createHookHost(() => useConnectionLifecycle({
      connectionStatusRef: statusRef,
      setConnectionStatus: (next) => {
        statusRef.current = typeof next === "function" ? next(statusRef.current) : next;
        host.rerender();
      },
      canEditOperatorSettingsRef: { current: true },
      probeDelayMs: 5,
      postJsonFn: async (path) => {
        paths.push(path);
        return path === "/api/connection/check" ? check() : { ok: true, status: 200, data: { success: true, result: {} } };
      },
    }));
    try {
      host.render({});
      await run({
        press: (options) => pressEstop({
          sendStop: async (path, body) => {
            assert.equal(path, "/api/safe-action");
            sent.push(withoutAge(body));
            return estop(body, sent.length);
          },
          ...options,
        }),
        // 依次关掉弹窗，看用户会按什么顺序看到哪些提示
        drain() {
          const seen = [];
          for (let head = dialogs.getCurrentDialog(); head; head = dialogs.getCurrentDialog()) {
            seen.push(head);
            dialogs.resolveDialog(head.id, true);
          }
          return seen;
        },
        sent, paths, save, statusRef, dialogs,
      });
    } finally {
      host.unmount();
      dialogs.resetDialogs();
      unsubscribe();
    }
  });
}

test("按下的同一刻就发出唯一一个请求，不查任务、不等连接状态", async () => {
  await rig(async ({ press, sent, paths }) => {
    const pending = press();
    assert.deepEqual(sent, [{ ...PLAIN, startup_candidate: CANDIDATE_B }], "不等任何异步步骤");
    await pending;
    await flushTick(5);
    assert.equal(sent.length, 1);
    assert.ok(!paths.includes("/api/jobs/stop-targets"));
  });
});

test("界面以为连着哪台都不写进请求，由后端按它自己的连接决定", async () => {
  await rig(async ({ press, sent, statusRef }) => {
    statusRef.current = { connected: true, targetKey: "network:192.0.2.1:23" };
    await press();
    assert.deepEqual(sent, [{ ...PLAIN, startup_candidate: CANDIDATE_B }]);
  });
});

test("改过地址后不再带启动候选，改回去也一样；没存过地址时也不带", async () => {
  await rig(async ({ press, sent, save }) => {
    save("192.0.2.1");
    await flushTick(5);
    await press();
    save("192.0.2.2");
    await flushTick(5);
    await press();
    assert.deepEqual(sent, [PLAIN, PLAIN]);
  });
  await rig(async ({ press, sent }) => {
    await press();
    assert.deepEqual(sent, [PLAIN]);
  }, { remember: false });
});

test("必改 3、4：按下之后自动连接成功或失败，界面都不再补发", async () => {
  for (const connected of [true, false]) {
    await rig(async ({ press, sent, paths }) => {
      await press();
      await flushTick(40);
      assert.ok(paths.includes("/api/connection/check"), "自动连接照常进行");
      assert.equal(sent.length, 1, `自动连接${connected ? "成功" : "失败"}后不得再发`);
    }, {
      estop: () => ({ ok: false, status: 0, data: { success: false, result: "网络连接失败" } }),
      check: async () => ({
        ok: true, status: 200,
        data: { success: true, result: { connected, network_connected: connected, summary: "" } },
      }),
    });
  }
});

test("必改 1：上一次还没返回时再按，每按一次立刻各发一次，不合并也不排队", async () => {
  const answers = [];
  await rig(async ({ press, sent, dialogs }) => {
    const pending = [press()];
    assert.equal(sent.length, 1);
    pending.push(press());
    assert.equal(sent.length, 2, "第二次按下当场就发");
    assert.match(dialogs.getCurrentDialog().message, /上一次急停请求还没有返回/);
    pending.push(press());
    assert.equal(sent.length, 3);
    for (const answer of answers) answer(reply(machine(A, true)));
    await Promise.all(pending);
  }, { estop: () => new Promise((resolve) => { answers.push(resolve); }) });
});

test("逐台展示：没停住的排前面、写明地址，已写出的说明不等于停稳", async () => {
  await rig(async ({ press, drain }) => {
    const outcome = await press();
    assert.equal(outcome.sent, false);
    const seen = drain();
    assert.deepEqual(seen.map((item) => [item.title, item.tone]), [["急停未确认", "error"], ["已发送急停", "warning"]]);
    assert.match(seen[0].message, /192\.0\.2\.1:23.*实体急停/);
    assert.doesNotMatch(seen[0].message, /192\.0\.2\.2/);
    assert.match(seen[1].message, /192\.0\.2\.2:23[\s\S]*停止尚未确认/);
  }, { estop: () => reply(machine(B, true), machine(A, false)) });
});

test("同一台的新结果才能顶掉它的旧失败提示", async () => {
  await rig(async ({ press, drain }) => {
    await press();
    await press();
    let seen = drain();
    assert.match(seen[0].message, /192\.0\.2\.1:23/, "B 停住了不能盖掉 A 的失败");
    assert.equal(seen[0].tone, "error");
    await press();
    await press();
    seen = drain();
    assert.ok(seen.every((item) => item.tone !== "error"), "A 停住后旧失败提示撤掉");
  }, {
    estop: (_body, n) => [
      reply(machine(A, false)), reply(machine(B, true)),
      reply(machine(A, false)), reply(machine(A, true), machine(B, true)),
    ][n - 1],
  });
});

test("后端没回音或说没有设备可停：明说没发出去，请按实体急停", async () => {
  for (const response of [
    { ok: false, status: 0, data: { success: false, result: "请求超时（12000 ms 未响应），后端是否已处理未知" } },
    { ok: false, status: 400, data: { success: false, result: "没有正在刻或连着的设备，急停没有发出", targets: [] } },
  ]) {
    await rig(async ({ press, drain }) => {
      assert.equal((await press()).sent, false);
      const [only, ...rest] = drain();
      assert.equal(rest.length, 0);
      assert.equal(only.tone, "error");
      assert.ok(only.message.includes(response.data.result) && only.message.includes("实体急停"));
    }, { estop: () => response });
  }
});

test("0.5 秒没回音先提示按实体急停，结果回来后撤掉", async () => {
  let answer;
  await rig(async ({ press, dialogs, drain }) => {
    const pending = press();
    await flushTick(300);
    assert.equal(dialogs.getCurrentDialog(), null);
    await flushTick(300);
    assert.match(dialogs.getCurrentDialog().message, /还没有收到回音.*实体急停/);
    answer(reply(machine(A, true)));
    await pending;
    assert.deepEqual(drain().map((item) => item.title), ["已发送急停"]);
  }, { estop: () => new Promise((resolve) => { answer = resolve; }) });
});

test("按下时等待确认的弹窗立刻作废，结果按取消算", async () => {
  const { announceEstopPressed, onEstopPressed, estopPressCount } = await ssrLoadModule("/src/shared/job/estopBus.js");
  await rig(async ({ press, dialogs }) => {
    const off = onEstopPressed(() => dialogs.abandonDialogs());
    const confirm = dialogs.showConfirm("开始刻？", { title: "确认开刻" });
    const before = estopPressCount();
    void press();
    assert.equal(await confirm, false);
    assert.equal(estopPressCount(), before + 1, "确认后还在等的流程据此不再发送");
    off();
    announceEstopPressed();
  });
});

test("取消单个试刻：只带任务编号，不带启动候选", async () => {
  await rig(async ({ press, sent, drain }) => {
    await press({ job: { id: "cal-1", target: A } });
    assert.deepEqual(sent, [{ ...PLAIN, job_id: "cal-1" }]);
    assert.equal(drain()[0].title, "已发送急停");
  }, { estop: () => ({ ok: true, status: 200, data: { success: true, result: "急停 0x18 已发送" } }) });
});

test("不变量：不指明机器的急停只有一个入口，前端源码里不再有挑目标的代码", () => {
  const root = new URL("../src/", import.meta.url);
  const files = readdirSync(root, { recursive: true }).filter((name) => /\.jsx?$/.test(name));
  const read = (name) => readFileSync(new URL(name.replaceAll("\\", "/"), root), "utf8");
  const senders = files.filter((name) => /action:\s*"emergency_stop"/.test(read(name))).map((name) => name.replaceAll("\\", "/")).sort();
  // 浮层只停用户点的那一台：任务编号，或后端报告的正在运行的那台
  assert.deepEqual(senders, ["components/JobProgressDock.jsx", "shared/job/jobProgressState.js", "shared/job/usePageEstop.js"]);
  for (const name of files) {
    assert.doesNotMatch(read(name), /trackInFlight|claimTarget|startup_target|connectedEstopTarget|requestEmergencyStop/, name);
  }
});

test("设备地址文字解析成连接参数与设备键；空串口不是有效地址", async () => {
  const { estopTargetArgs, estopTargetFromDescription, estopTargetKey } = await ssrLoadModule("/src/shared/job/globalEstop.js");
  assert.deepEqual(estopTargetFromDescription("serial:COM3:115200"), { connection_mode: "serial", port: "COM3", baudrate: 115200 });
  assert.deepEqual(estopTargetFromDescription("serial:/dev/cu.usbserial-1410:115200"), {
    connection_mode: "serial", port: "/dev/cu.usbserial-1410", baudrate: 115200,
  });
  assert.deepEqual(estopTargetFromDescription("network:127.0.0.1:23"), { connection_mode: "network", host: "127.0.0.1", telnet_port: 23 });
  assert.deepEqual(estopTargetFromDescription("network:[::1]:2323"), { connection_mode: "network", host: "::1", telnet_port: 2323 });
  for (const empty of ["serial::115200", "serial:", "serial://:115200", "serial:@115200"]) {
    assert.equal(estopTargetFromDescription(empty), null, empty);
  }
  assert.equal(estopTargetArgs({ connection_mode: "serial", port: " " }), null);
  assert.equal(estopTargetArgs({ connection_mode: "network", network_host: "192.0.2.2" }).telnet_port, 23);
  assert.equal(estopTargetKey("COM3@115200"), estopTargetKey({ connection_mode: "serial", port: "com3", baudrate: 115200 }));
  assert.notEqual(estopTargetKey("/dev/ttyUSB0@115200"), estopTargetKey("/dev/ttyusb0@115200"));
});
