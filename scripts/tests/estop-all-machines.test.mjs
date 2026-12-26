// 急停一按全停：真实 moss-host 接两台回环模拟机验收（2026-12-26 用户拍板）。全程不碰真机，不等同于实机验收。
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { resolveHostBinary, startIsolatedHost } from "../laser-bench/bench-common.mjs";
import { startGrblSimulator } from "../laser-bench/sim-grbl.mjs";

let hostBin = null;
try {
  hostBin = resolveHostBinary();
} catch {
  hostBin = null;
}
const needsHost = { skip: !hostBin && "未构建 moss-host 二进制", timeout: 60_000 };

async function until(check, what, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await check();
    if (value) return value;
    assert.ok(Date.now() < deadline, `等不到：${what}`);
    await new Promise((done) => setTimeout(done, 10));
  }
}

const resets = (sim) => sim.events.filter((event) => event.byte === 0x18).length;
const motionLines = (sim) => sim.lines.filter((entry) => /\bG0?[0-3]\b|\b[XY]-?\d/i.test(entry.line)).length;

/** 一个真实后端加 `count` 台慢速模拟机；每行 40 毫秒才回 ok，够在刻的途中按急停。 */
async function withMachines(count, run) {
  const root = mkdtempSync(join(tmpdir(), "moss-estop-all-"));
  const sims = [];
  let host;
  try {
    for (let i = 0; i < count; i += 1) sims.push(await startGrblSimulator({ profile: "fluidnc", ackDelayMs: 40 }));
    host = await startIsolatedHost({
      exePath: hostBin,
      runtimeDir: root,
      enableProcessTrace: false,
      envOverrides: { MOSS_DISABLE_MODEL_CATALOG_AUTO_SYNC: "true" },
    });
    const post = async (path, body = {}, headers = {}) => {
      const response = await fetch(`${host.baseUrl}${path}`, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...headers },
        body: JSON.stringify(body),
      });
      return { status: response.status, body: await response.json() };
    };
    const address = (sim) => ({
      connection_mode: "network",
      host: "127.0.0.1",
      network_host: "127.0.0.1",
      telnet_port: sim.port,
      network_telnet_port: sim.port,
    });
    const connect = async (sim) => {
      const reply = await post("/api/connection/check", address(sim));
      assert.equal(reply.body?.result?.connected, true, JSON.stringify(reply.body));
    };
    /** 生成一份文字刀路并发给 `sim`，等它真的开始走才返回任务编号。 */
    const engrave = async (sim, headers = {}) => {
      const preview = await post("/api/text-task/generate", {
        text: "MOSS",
        font_size_mm: 12,
        text_fill: "outline",
        material: "椴木",
        thickness_mm: 3,
      });
      const id = preview.body?.result?.workflow_id;
      assert.ok(id, JSON.stringify(preview.body));
      const sent = await post("/api/workflow", { action: "confirm_send", workflow_id: id, confirmed: true, ...address(sim) }, headers);
      assert.equal(sent.status, 200, JSON.stringify(sent.body));
      await until(() => motionLines(sim) >= 3, "任务开始走刀");
      return id;
    };
    const stopTargets = async () => (await (await fetch(`${host.baseUrl}/api/jobs/stop-targets`)).json()).result.jobs;
    const estop = (extra = {}) => post("/api/safe-action", { action: "emergency_stop", confirmed: true, ...extra });
    const sentTo = (reply) =>
      Object.fromEntries((reply.body.targets || []).map((item) => [sims.findIndex((sim) => item.target.includes(`:${sim.port}`)), item.sent]));
    /** 停下后再等一会儿，确认没有新的运动行。 */
    const staysStopped = async (sim) => {
      const before = motionLines(sim);
      await new Promise((done) => setTimeout(done, 400));
      assert.equal(motionLines(sim), before, "急停后不得再收到运动行");
    };
    await run({ sims, post, address, connect, engrave, estop, sentTo, stopTargets, staysStopped });
  } finally {
    await host?.stop().catch(() => null);
    for (const sim of sims) await sim.close().catch(() => null);
    rmSync(root, { recursive: true, force: true });
  }
}

test("两台同时在刻：按一次急停，两台都收到 0x18 并停下", needsHost, () =>
  withMachines(2, async ({ sims: [a, b], engrave, estop, sentTo, staysStopped }) => {
    await engrave(a);
    await engrave(b);
    const reply = await estop();
    assert.equal(reply.status, 200, JSON.stringify(reply.body));
    assert.deepEqual(sentTo(reply), { 0: true, 1: true });
    await until(() => resets(a) > 0 && resets(b) > 0, "两台都收到 0x18");
    await Promise.all([staysStopped(a), staysStopped(b)]);
  }));

test("A 在刻、B 只是连着：两台都收到 0x18", needsHost, () =>
  withMachines(2, async ({ sims: [a, b], connect, engrave, estop, sentTo, staysStopped }) => {
    await engrave(a);
    await connect(b);
    const reply = await estop();
    assert.deepEqual(sentTo(reply), { 0: true, 1: true }, JSON.stringify(reply.body));
    await until(() => resets(a) > 0 && resets(b) > 0, "两台都收到 0x18");
    await staysStopped(a);
  }));

test("一台连不上：另一台照样马上停，结果逐台写明", needsHost, () =>
  withMachines(2, async ({ sims: [a, b], engrave, estop, sentTo, stopTargets, staysStopped }) => {
    await engrave(b);
    await b.close();
    await until(async () => (await stopTargets()).some((job) => job.state === "unknown"), "断线的任务转成状态不明");
    await engrave(a);
    const pressed = Date.now();
    const pending = estop();
    await until(() => resets(a) > 0, "连得上的那台收到 0x18", 500);
    assert.ok(Date.now() - pressed < 500, "不得等连不上的那台");
    const reply = await pending;
    assert.ok(Date.now() - pressed < 6000, "整次急停有时限");
    assert.deepEqual(sentTo(reply), { 0: true, 1: false }, JSON.stringify(reply.body));
    assert.equal(reply.body.success, false, "有一台没停到就不能报成功");
    await staysStopped(a);
  }));

test("只停一条任务：按任务编号急停，另一台继续刻", needsHost, () =>
  withMachines(2, async ({ sims: [a, b], engrave, estop, staysStopped }) => {
    const jobA = await engrave(a);
    await engrave(b);
    const reply = await estop({ job_id: jobA });
    assert.equal(reply.status, 200, JSON.stringify(reply.body));
    await until(() => resets(a) > 0, "点名的那台收到 0x18");
    await staysStopped(a);
    const before = motionLines(b);
    await until(() => motionLines(b) > before, "另一台继续走刀");
    assert.equal(resets(b), 0);
  }));

for (const byJob of [false, true]) {
  test(`正在刻时断网又恢复：按一次急停就重连并发出 0x18（${byJob ? "只停这条任务" : "顶栏全停"}）`, needsHost, () =>
    withMachines(1, async ({ sims: [a], engrave, estop }) => {
      const job = await engrave(a);
      a.disconnectClients();
      const reply = await estop(byJob ? { job_id: job } : {});
      assert.equal(reply.status, 200, JSON.stringify(reply.body));
      await until(() => resets(a) > 0, "恢复后收到 0x18");
    }));
}

test("刚打开还没连上：发给要自动连接的那台；已经连着别的机器时不发给它", needsHost, () =>
  withMachines(2, async ({ sims: [a, b], address, connect, estop, sentTo }) => {
    const candidate = { startup_candidate: { ...address(b), opened_ms_ago: 100 } };
    const first = await estop(candidate);
    assert.deepEqual(sentTo(first), { 1: true }, JSON.stringify(first.body));
    await until(() => resets(b) === 1, "启动候选收到 0x18");

    await connect(a);
    const second = await estop(candidate);
    assert.deepEqual(sentTo(second), { 0: true }, JSON.stringify(second.body));
    await until(() => resets(a) > 0, "连着的那台收到 0x18");
    assert.equal(resets(b), 1, "不得再发给没连着的保存地址");
  }));

test("空跑测试途中按不指明机器的急停：机器停下，授权立即作废", needsHost, () =>
  withMachines(1, async ({ sims: [a], post, connect, engrave, estop, staysStopped }) => {
    await connect(a);
    const settings = await post("/api/settings", { laser_dry_run_enabled: true });
    assert.equal(settings.body.success, true, JSON.stringify(settings.body));
    const dryrun = { "X-Moss-Bench": "dryrun" };
    const start = async () => {
      const reply = await post("/api/bench/run/start", {}, dryrun);
      assert.equal(reply.status, 200, JSON.stringify(reply.body));
      return { ...dryrun, "X-Moss-Bench-Run": reply.body.result.run_id };
    };

    // 还没动作时按急停，授权也要作废
    const idle = await start();
    await estop();
    const idleBeat = await post("/api/bench/run/heartbeat", {}, idle);
    assert.equal(idleBeat.body.detail?.error_code, "bench_run_revoked", JSON.stringify(idleBeat.body));

    await connect(a);
    const running = await start();
    const before = resets(a);
    await engrave(a, running);
    await estop();
    await until(() => resets(a) > before, "空跑中的机器收到 0x18");
    const beat = await post("/api/bench/run/heartbeat", {}, running);
    assert.equal(beat.body.detail?.error_code, "bench_run_revoked", JSON.stringify(beat.body));
    const state = await post("/api/bench/run/status", {}, running);
    assert.equal(state.body.result.reason, "estop", JSON.stringify(state.body));
    await staysStopped(a);
    assert.ok(a.lines.every((entry) => !/\bS0*[1-9]/i.test(entry.line)), "空跑全程不得出光");
  }));
