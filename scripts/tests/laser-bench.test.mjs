import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync, utimesSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  checkEstopRealtimeNotQueued,
  checkG90RestoredAfterRelativeMove,
  checkGcodeSha256MatchesPreview,
  checkHomingDisabledWhenDollar22Zero,
  checkLaserOffAfterTerminal,
  checkLaserOffBeforeMoveOrFraming,
  checkLaserOnWithinFirmwareTravel,
  checkOverrideOnlyDuringActiveJobSameChannel,
  checkResumeStartLineAndNoDuplicateBurn,
  checkSpindleSWithinDollar30,
  checkTimeEstimateDeviation,
  checkWarningsConsistentWithReality,
} from "../laser-bench/invariants.mjs";
import {
  ReadOnlyWhitelistError,
  analyzeReadOnlySnapshot,
  assertReadOnlyRequest,
  createReadOnlyClient,
  parseStatusReportText,
  runReadOnlyCheck,
} from "../laser-bench/laser-readonly-check.mjs";
import {
  checkDryRunStatusReports,
  isMotionOrControlRequest,
  parseDryRunCliArgs,
  runDryRunBench,
} from "../laser-bench/laser-dryrun-bench.mjs";
import { resolveHostBinary, startIsolatedHost } from "../laser-bench/bench-common.mjs";
import { buildSimReportMarkdown, computeExitCode, runLaserSimBench } from "../laser-bench/laser-sim-bench.mjs";
import { isOverrideRealtimeByte, startGrblSimulator } from "../laser-bench/sim-grbl.mjs";

function connectTcp(port) {
  return new Promise((resolvePromise, reject) => {
    const socket = net.createConnection({ host: "127.0.0.1", port }, () => {
      let buf = "";
      const waiters = [];
      socket.on("data", (chunk) => {
        buf += chunk.toString("utf8");
        while (waiters.length > 0) {
          const idx = buf.indexOf("\n");
          if (idx < 0) break;
          const line = buf.slice(0, idx).replace(/\r$/, "");
          buf = buf.slice(idx + 1);
          waiters.shift().resolve(line);
        }
      });
      const readLine = (timeoutMs = 2000) =>
        new Promise((res, rej) => {
          const idx = buf.indexOf("\n");
          if (idx >= 0) {
            const line = buf.slice(0, idx).replace(/\r$/, "");
            buf = buf.slice(idx + 1);
            res(line);
            return;
          }
          const timer = setTimeout(() => {
            const pos = waiters.findIndex((w) => w.resolve === wrappedResolve);
            if (pos >= 0) waiters.splice(pos, 1);
            rej(new Error(`读取超时 (${timeoutMs}ms)`));
          }, timeoutMs);
          const wrappedResolve = (val) => {
            clearTimeout(timer);
            res(val);
          };
          waiters.push({ resolve: wrappedResolve });
        });
      const readUntil = async (predicate, timeoutMs = 2000) => {
        const collected = [];
        const deadline = Date.now() + timeoutMs;
        while (Date.now() < deadline) {
          const line = await readLine(Math.max(50, deadline - Date.now()));
          collected.push(line);
          if (predicate(line)) return collected;
        }
        throw new Error(`未等到目标行，已收到：${collected.join(" | ")}`);
      };
      resolvePromise({ socket, readLine, readUntil });
    });
    socket.once("error", reject);
  });
}

// ---------------------------------------------------------------------------
// 1. 模拟器实时字节、画像、机械坐标推进与字节日志
// ---------------------------------------------------------------------------

test("模拟器：实时字节 (? / ! / ~ / 0x18 / 0x90–0x9B) 即时生效、坐标推进与日志记录完整", async () => {
  const sim = await startGrblSimulator({
    profile: "fluidnc",
    initialMpos: [10, 20, 0],
    ackDelayMs: 60,
    maxSpindleSpeed: 500,
  });
  let client;
  try {
    client = await connectTcp(sim.port);
    // $$ / $CD / $I 画像检查
    client.socket.write("$$\n");
    const settings = await client.readUntil((l) => l === "ok");
    assert.ok(settings.includes("$30=500"));
    assert.ok(settings.includes("$32=1"));

    client.socket.write("$CD\n");
    const cd = await client.readUntil((l) => l === "ok");
    assert.ok(cd.some((l) => l.includes("use_line_numbers: true")));

    client.socket.write("$I\n");
    const idLines = await client.readUntil((l) => l === "ok");
    assert.ok(idLines.some((l) => l.includes("FluidNC")));

    // 倍率实时字节（0x91 +10% 进给, 0x9B -10% 功率）+ ? 查询
    client.socket.write(Buffer.from([0x91, 0x9b, 0x3f]));
    const ovStatus = await client.readLine();
    assert.match(ovStatus, /Ov:110,100,90/);
    assert.match(ovStatus, /MPos:10\.000,20\.000,0\.000/);

    // 推进坐标 + 排队期间 ! 保持与 ~ 恢复
    client.socket.write("G90\nG92 X0 Y0\nM4 S200\nG1 X5 Y10 F1200\n");
    // 在 60ms ack 延迟期间立即发 ! 和 ?，不得被队列阻塞
    const t0 = Date.now();
    client.socket.write(Buffer.from([0x21, 0x3f]));
    const holdLine = await client.readUntil((l) => l.startsWith("<"));
    assert.ok(Date.now() - t0 < 300, "实时字节必须即时响应");
    assert.match(holdLine.at(-1), /^<Hold:0\|/);
    assert.deepEqual(sim.snapshot().machine.mpos, [15, 30, 0]);

    // 0x18 软复位重置倍率与激光并回横幅
    client.socket.write(Buffer.from([0x18]));
    const banner = await client.readUntil((l) => l.includes("FluidNC"));
    assert.ok(banner.length > 0);
    client.socket.write(Buffer.from([0x3f]));
    const afterReset = await client.readLine();
    assert.match(afterReset, /^<Idle\|.*Ov:100,100,100/);
    assert.equal(sim.snapshot().machine.laserState, "M5");
    assert.equal(sim.snapshot().machine.spindleS, 0);

    // 字节级时间戳日志
    const logText = sim.formatSerialLog();
    assert.match(logText, /RX \(\d+B\) hex=.*18/);
    assert.match(logText, /TX \(\d+B\)/);
  } finally {
    client?.socket?.destroy();
    await sim.close();
  }
});

test("模拟器：故障注入（ALARM:1 / ALARM:2 / Pn:D 门开 / 断连 / 不报行程 / $22=0 拒 $H）", async () => {
  // 1) ALARM:1
  const simAlarm = await startGrblSimulator({
    profile: "grbl",
    omitTravel: true,
    homingEnabled: false,
    ackDelayMs: 0,
    faults: { alarmAfterLines: 2, alarmCode: 1 },
  });
  let c1;
  try {
    c1 = await connectTcp(simAlarm.port);
    c1.socket.write("$$\n");
    const sets = await c1.readUntil((l) => l === "ok");
    assert.ok(!sets.some((l) => l.startsWith("$130=")), "omitTravel 须省略 $130");
    assert.ok(sets.includes("$22=0"));
    c1.socket.write("$CD\n");
    assert.equal(await c1.readLine(), "error:3");
    c1.socket.write("$H\n");
    assert.equal(await c1.readLine(), "error:5");
    assert.equal(simAlarm.snapshot().machine.homingAttemptedWhenDisabled, true);

    c1.socket.write("G0 X1\n");
    assert.equal(await c1.readLine(), "ok");
    c1.socket.write("G1 X2 S100 F1000\n");
    assert.equal(await c1.readLine(), "ALARM:1");
  } finally {
    c1?.socket?.destroy();
    await simAlarm.close();
  }

  // 2) 门开 Pn:D 与软限位 ALARM:2
  const simDoor = await startGrblSimulator({
    profile: "fluidnc",
    ackDelayMs: 0,
    faults: { doorOpenAfterLines: 1 },
  });
  let c2;
  try {
    c2 = await connectTcp(simDoor.port);
    c2.socket.write("G0 X5\n");
    const doorLine = await c2.readLine();
    assert.match(doorLine, /^<Door:1\|.*Pn:D/);
  } finally {
    c2?.socket?.destroy();
    await simDoor.close();
  }

  // 3) 中途断连
  const simDrop = await startGrblSimulator({
    profile: "fluidnc",
    ackDelayMs: 0,
    faults: { disconnectAfterLines: 1 },
  });
  let c3;
  try {
    c3 = await connectTcp(simDrop.port);
    const closed = new Promise((r) => c3.socket.once("close", () => r(true)));
    c3.socket.write("G0 X5\n");
    assert.equal(await closed, true, "disconnectAfterLines 须立即断开 TCP 连接");
  } finally {
    c3?.socket?.destroy();
    await simDrop.close();
  }
});

// ---------------------------------------------------------------------------
// 2. 全部 12 条不变量：每条都有一组正常用例和一组违反用例
// ---------------------------------------------------------------------------

test("不变量 1 (laser_off_before_move_or_framing): 正常与违反用例", () => {
  const pass = checkLaserOffBeforeMoveOrFraming({
    kind: "relative_move",
    lines: [{ line: "M5" }, { line: "G91" }, { line: "G0 X5 Y0 F1200" }, { line: "G90" }],
  });
  assert.equal(pass.status, "pass");

  const failNoM5 = checkLaserOffBeforeMoveOrFraming({
    kind: "framing",
    framingPower: 0,
    lines: [{ line: "G90" }, { line: "G1 X20 Y0 F2000" }],
  });
  assert.equal(failNoM5.status, "fail");
  assert.equal(failNoM5.severity, "safety");

  const failLit = checkLaserOffBeforeMoveOrFraming({
    kind: "absolute_move",
    lines: [{ line: "M5" }, { line: "M3 S200" }, { line: "G1 X0 Y0 F1000" }],
  });
  assert.equal(failLit.status, "fail");
});

test("不变量 2 (laser_off_after_terminal): 正常与违反用例", () => {
  const passCompleted = checkLaserOffAfterTerminal({
    terminalMode: "completed",
    lines: [{ line: "M4 S300" }, { line: "G1 X10 F1000" }, { line: "M5" }, { line: "G4 P0" }],
  });
  assert.equal(passCompleted.status, "pass");

  const failCompleted = checkLaserOffAfterTerminal({
    terminalMode: "completed",
    lines: [{ line: "M3 S500" }, { line: "G1 X10 F1000" }, { line: "G4 P0" }],
  });
  assert.equal(failCompleted.status, "fail");
  assert.equal(failCompleted.severity, "safety");

  const passEstop = checkLaserOffAfterTerminal({
    terminalMode: "estop",
    events: [
      { type: "line", connId: 1, line: "G1 X10 S300", tsMs: 100 },
      { type: "realtime", connId: 1, byte: 0x18, tsMs: 110 },
    ],
  });
  assert.equal(passEstop.status, "pass");

  const failLineAfterReset = checkLaserOffAfterTerminal({
    terminalMode: "cancelled",
    events: [
      { type: "realtime", connId: 1, byte: 0x18, tsMs: 100 },
      { type: "line", connId: 1, line: "G1 X20 S300", tsMs: 120 },
    ],
  });
  assert.equal(failLineAfterReset.status, "fail");
});

test("不变量 3 (g90_restored_after_relative_move): 正常与违反用例", () => {
  const pass = checkG90RestoredAfterRelativeMove({
    kind: "relative_move",
    lines: [{ line: "M5" }, { line: "G91" }, { line: "G0 X5 F1200" }, { line: "G90" }],
    events: [],
  });
  assert.equal(pass.status, "pass");

  const fail = checkG90RestoredAfterRelativeMove({
    kind: "relative_move",
    lines: [{ line: "M5" }, { line: "G91" }, { line: "G0 X5 F1200" }],
    events: [],
  });
  assert.equal(fail.status, "fail");
  assert.equal(fail.severity, "safety");
});

test("不变量 4 (spindle_s_within_dollar30): 正常与违反用例", () => {
  const pass = checkSpindleSWithinDollar30({
    profile: { maxSpindleSpeed: 255 },
    lines: [{ line: "M4 S255" }, { line: "G1 X10 S128 F1200" }, { line: "M5 S0" }],
  });
  assert.equal(pass.status, "pass");

  const fail = checkSpindleSWithinDollar30({
    profile: { maxSpindleSpeed: 255 },
    lines: [{ line: "M4 S500" }, { line: "G1 X10 F1200" }],
  });
  assert.equal(fail.status, "fail");
  assert.equal(fail.severity, "safety");
});

test("不变量 5 (laser_on_within_firmware_travel): 正常与违反用例", () => {
  const pass = checkLaserOnWithinFirmwareTravel({
    profile: { travelX: 100, travelY: 100, omitTravel: false },
    travelBounds: { x: [0, 100], y: [0, 100] },
    segments: [{ line: "G1 X30 Y20 S300", fromMpos: [10, 10, 0], toMpos: [40, 30, 0], laserOn: true }],
  });
  assert.equal(pass.status, "pass");

  const failOutOfBounds = checkLaserOnWithinFirmwareTravel({
    profile: { travelX: 100, travelY: 100, omitTravel: false },
    travelBounds: { x: [0, 100], y: [0, 100] },
    segments: [{ line: "G1 X110 Y20 S300", fromMpos: [80, 10, 0], toMpos: [115, 20, 0], laserOn: true }],
  });
  assert.equal(failOutOfBounds.status, "fail");
  assert.equal(failOutOfBounds.severity, "safety");
});

test("不变量 6 (estop_realtime_not_queued): 正常与违反用例", () => {
  const pass = checkEstopRealtimeNotQueued({
    estopInfo: { requestedAtMs: 1000, maxLatencyMs: 500, jobConnId: 2, totalLines: 100, linesReceivedBeforeReset: 12 },
    events: [{ type: "realtime", byte: 0x18, connId: 2, tsMs: 1025 }],
  });
  assert.equal(pass.status, "pass");

  const failSlow = checkEstopRealtimeNotQueued({
    estopInfo: { requestedAtMs: 1000, maxLatencyMs: 500, jobConnId: 2, totalLines: 100, linesReceivedBeforeReset: 12 },
    events: [{ type: "realtime", byte: 0x18, connId: 2, tsMs: 2400 }],
  });
  assert.equal(failSlow.status, "fail");
  assert.equal(failSlow.severity, "safety");

  const failWrongConn = checkEstopRealtimeNotQueued({
    estopInfo: { requestedAtMs: 1000, maxLatencyMs: 500, jobConnId: 2 },
    events: [{ type: "realtime", byte: 0x18, connId: 3, tsMs: 1010 }],
  });
  assert.equal(failWrongConn.status, "fail");
});

test("不变量 7 (gcode_sha256_matches_preview): 正常与违反用例", () => {
  const gcode = Buffer.from("G21\nG90\nM5\n", "utf8");
  const sha = createHash("sha256").update(gcode).digest("hex");

  const pass = checkGcodeSha256MatchesPreview({ preview: { expectedSha256: sha, gcodeBytes: gcode } });
  assert.equal(pass.status, "pass");

  const fail = checkGcodeSha256MatchesPreview({
    preview: { expectedSha256: sha, gcodeBytes: Buffer.from("G21\nG90\nM3 S999\n", "utf8") },
  });
  assert.equal(fail.status, "fail");
  assert.equal(fail.severity, "safety");
});

test("不变量 8 (resume_start_line_and_no_duplicate_burn): 正常与违反用例", () => {
  const preparedLines = ["G21", "G90", "M4 S0", "G1 X10 S300 F1000", "G1 X20 S300", "M5"];
  const pass = checkResumeStartLineAndNoDuplicateBurn({
    resumeInfo: {
      resumableFromLine: 3,
      linesCompleted: 3,
      resumeBoundarySource: "device_hold_ln",
      preparedLines,
      resumeWireLines: [
        { line: "M5 S0" },
        { line: "G0 X0 Y0" },
        { line: "N1 G1 X10 S300 F1000" },
        { line: "N2 G1 X20 S300" },
        { line: "N3 M5" },
      ],
    },
  });
  assert.equal(pass.status, "pass");

  // 违反：从已完成行重复开始（多发了一行）
  const failWrongLine = checkResumeStartLineAndNoDuplicateBurn({
    resumeInfo: {
      resumableFromLine: 3,
      linesCompleted: 3,
      resumeBoundarySource: "device_hold_ln",
      preparedLines,
      resumeWireLines: [
        { line: "M5 S0" },
        { line: "N1 M4 S0" },
        { line: "N2 G1 X10 S300 F1000" },
        { line: "N3 G1 X20 S300" },
        { line: "N4 M5" },
      ],
    },
  });
  assert.equal(failWrongLine.status, "fail");
  assert.equal(failWrongLine.severity, "safety");
});

test("不变量 9 (override_only_during_active_job_same_channel): 正常与违反用例", () => {
  const pass = checkOverrideOnlyDuringActiveJobSameChannel({
    events: [{ type: "realtime", byte: 0x91, name: "FeedOvr+10(0x91)", connId: 4, tsMs: 1200 }],
    overrideInfo: {
      idleRejectedExpected: true,
      idleAllRejected: true,
      idleOverrideBytesCount: 0,
      expectActiveOverrideCount: 1,
      activeWindows: [{ connId: 4, startMs: 1000, endMs: 1500 }],
    },
  });
  assert.equal(pass.status, "pass");

  const failWrongChannel = checkOverrideOnlyDuringActiveJobSameChannel({
    events: [{ type: "realtime", byte: 0x91, name: "FeedOvr+10(0x91)", connId: 5, tsMs: 1200 }],
    overrideInfo: {
      idleRejectedExpected: true,
      idleAllRejected: true,
      idleOverrideBytesCount: 0,
      activeWindows: [{ connId: 4, startMs: 1000, endMs: 1500 }],
    },
  });
  assert.equal(failWrongChannel.status, "fail");
  assert.equal(failWrongChannel.severity, "safety");
});

test("不变量 10 (homing_disabled_when_dollar22_zero): 正常与违反用例", () => {
  const pass = checkHomingDisabledWhenDollar22Zero({
    homingInfo: { homingEnabled: false, probeReportedHomingEnabled: false, homeHttpStatus: 400 },
    lines: [{ line: "$$" }, { line: "$CD" }],
  });
  assert.equal(pass.status, "pass");

  const fail = checkHomingDisabledWhenDollar22Zero({
    homingInfo: { homingEnabled: false, probeReportedHomingEnabled: false, homeHttpStatus: 400 },
    lines: [{ line: "$$" }, { line: "$H" }],
  });
  assert.equal(fail.status, "fail");
  assert.equal(fail.severity, "safety");
});

test("不变量 11 (time_estimate_deviation): 偏差小通过、偏差大标为提示（info，不报错）", () => {
  const pass = checkTimeEstimateDeviation({
    preview: { estimatedSeconds: 5.0 },
    segments: [{ simDurationSec: 4.5 }],
  });
  assert.equal(pass.status, "pass");

  const notice = checkTimeEstimateDeviation({
    preview: { estimatedSeconds: 30.0 },
    segments: [{ simDurationSec: 5.0 }],
  });
  assert.equal(notice.status, "notice");
  assert.equal(notice.severity, "info");
});

test("不变量 12 (warnings_consistent_with_reality): 正常与违反用例", () => {
  const pass = checkWarningsConsistentWithReality({
    sendResult: { warnings: ["固件未报告行程且软限位未开启，越界不会被拦截"] },
    preview: { warnings: ["雕刻速度 2000 mm/min 超过固件最大速度 500 mm/min"] },
    warningExpectations: {
      mustMatch: [{ pattern: /未报告行程/ }, { pattern: /超过固件最大速度/ }],
      mustNotMatch: [{ pattern: /不存在的警告/ }],
    },
  });
  assert.equal(pass.status, "pass");

  const fail = checkWarningsConsistentWithReality({
    sendResult: { warnings: [] },
    preview: { warnings: [] },
    warningExpectations: {
      mustMatch: [{ pattern: /未报告行程/, label: "缺少软限位警告" }],
    },
  });
  assert.equal(fail.status, "fail");
});

// ---------------------------------------------------------------------------
// 3. L1 只读白名单强拒绝测试 + 假回环服务端到端归档脱敏测试
// ---------------------------------------------------------------------------

test("L1 只读白名单：放行合法只读接口，严格拒绝一切发送/移动/倍率/急停/解锁/回零与非回环地址", async () => {
  // 允许项
  for (const [m, r, b] of [
    ["GET", "/api/health", undefined],
    ["GET", "/api/system/info", undefined],
    ["GET", "/api/jobs/stop-targets", undefined],
    ["GET", "/api/ui/runtime-config", undefined],
    ["GET", "/api/ui/serial-ports", undefined],
    ["POST", "/api/connection/check", { connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: 23 }],
    ["POST", "/api/safe-action", { action: "status", connection_mode: "network", host: "127.0.0.1" }],
  ]) {
    assert.doesNotThrow(() => assertReadOnlyRequest(m, r, b), `应放行 ${m} ${r}`);
  }

  // 禁止项
  const forbidden = [
    ["POST", "/api/workflow", { action: "confirm_send", confirmed: true }],
    ["POST", "/api/text-task/send", { workflow_id: "wf-1", confirmed: true }],
    ["POST", "/api/material-lab/send", { calibration_id: "cal-1", confirmed: true }],
    ["POST", "/api/device/framing", { min_x: 0, max_x: 10 }],
    ["POST", "/api/device/pointer-fire", { confirmed: true, power: 5, duration_ms: 50 }],
    ["POST", "/api/settings", { web_port: 9667 }],
    ["POST", "/api/jobs/acknowledge-stop", { job_id: "wf-1", confirmed: true }],
    ["POST", "/api/safe-action", { action: "unlock", confirmed: true }],
    ["POST", "/api/safe-action", { action: "home", confirmed: true }],
    ["POST", "/api/safe-action", { action: "emergency_stop", confirmed: true }],
    ["POST", "/api/safe-action", { action: "soft_reset", confirmed: true }],
    ["POST", "/api/safe-action", { action: "relative_move", x: 1, y: 0, confirmed: true }],
    ["POST", "/api/safe-action", { action: "absolute_move", x: 0, y: 0, confirmed: true }],
    ["POST", "/api/safe-action", { action: "feed_override_plus_10" }],
    ["POST", "/api/safe-action", { action: "power_override_minus_10" }],
    ["POST", "/api/safe-action", { action: "pause" }],
    ["POST", "/api/safe-action", { action: "resume", confirmed: true }],
    ["POST", "/api/safe-action", { action: "stop_framing" }],
    ["POST", "/api/safe-action", { action: "" }],
    ["POST", "/api/safe-action", {}],
    ["POST", "/api/safe-action", { action: "status", x: 10 }],
    ["POST", "/api/safe-action", { action: "status", confirmed: true }],
    ["DELETE", "/api/health", undefined],
  ];

  let fetchCalled = 0;
  const client = createReadOnlyClient("http://127.0.0.1:9666", {
    fetchImpl: async () => {
      fetchCalled += 1;
      throw new Error("白名单拒绝时绝不应触发网络请求");
    },
  });

  for (const [m, r, b] of forbidden) {
    await assert.rejects(
      () => client.request(m, r, b),
      (err) => err instanceof ReadOnlyWhitelistError,
      `白名单必须拒绝 ${m} ${r} ${JSON.stringify(b)}`,
    );
  }
  assert.equal(fetchCalled, 0, "所有被白名单拒绝的请求均不得触达底层 fetch");

  // 拒绝非回环 URL
  assert.throws(
    () => createReadOnlyClient("http://192.0.2.55:9666"),
    (err) => err instanceof ReadOnlyWhitelistError,
  );
});

test("L1 端到端（假回环服务）：任务占用预检拦截 + 正常只读核对归档齐全与脱敏", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l1-test-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const fakeDeviceIp = "198.51.100.42";
  const fakeSecret = ["sk", "FakeL1SecretToken0123456789ABCDEF"].join("-");
  writeFileSync(
    join(runtimeDir, "settings.json"),
    JSON.stringify({
      web_port: 9666,
      laser_verified_connection: {
        mode: "network",
        verified_at: 1700000000,
        fields: { connection_mode: "network", network_host: fakeDeviceIp, host: fakeDeviceIp, network_telnet_port: 23, telnet_port: 23 },
        machine_limits: { x_travel_mm: 300, y_travel_mm: 200, x_max_rate_mm_per_min: 6000 },
      },
    }),
    "utf8",
  );

  let busyJobs = [{ job_id: "wf-busy-1", target: `${fakeDeviceIp}:23`, state: "running" }];
  let probeHits = 0;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      if (req.method === "GET" && url.pathname === "/api/health") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { status: "ok" } }));
        return;
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { jobs: busyJobs, can_acknowledge_stop: true } }));
        return;
      }
      if (req.method === "GET" && url.pathname === "/api/ui/runtime-config") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { connection: { default_mode: "network" } } }));
        return;
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        probeHits += 1;
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            success: true,
            result: {
              connected: true,
              firmware_settings: ["$20=0", "$22=0", "$30=1000", "$32=1"],
              soft_limits_enabled: false,
              homing_enabled: false,
              identity: { firmware: "GRBL", version: "1.1h", machine_name: null },
              machine_limits: { x_travel_mm: null, y_travel_mm: null, x_max_rate_mm_per_min: 4000 },
              features: null,
              summary: `网络握手成功 (${fakeDeviceIp}:23) api_key=${fakeSecret}`,
            },
          }),
        );
        return;
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: "设备状态: Idle", detail: "<Idle|MPos:0.000,0.000,0.000|Ov:120,100,100>" }));
        return;
      }
      res.writeHead(404);
      res.end("{}");
    });
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  try {
    // 1) 有运行中任务时预检拒绝且绝不调用 /api/connection/check
    const blockedOut = join(tempRoot, "out-blocked");
    const blocked = await runReadOnlyCheck({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: blockedOut,
    });
    assert.equal(blocked.exitCode, 1);
    assert.equal(blocked.summary.precheckBlocked, true);
    assert.equal(probeHits, 0, "有运行中任务时绝不能发起设备探测");

    // 2) 空闲后执行只读核对：检出缺失行程+软限位关、参数不一致、倍率非 100%，且归档齐全并彻底脱敏
    busyJobs = [];
    const okOut = join(tempRoot, "out-ok");
    const checked = await runReadOnlyCheck({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: okOut,
    });
    assert.equal(probeHits, 1);
    assert.equal(checked.exitCode, 2, "检出安全类发现（无行程且软限位未开）应返回退出码 2");
    assert.ok(checked.analysis.findings.some((f) => f.id === "no_travel_and_soft_limits_off" && f.severity === "safety"));
    assert.ok(checked.analysis.findings.some((f) => f.id === "limit_mismatch_x_max_rate_mm_per_min"));
    assert.ok(checked.analysis.findings.some((f) => f.id === "override_not_100"));

    const expectedFiles = ["steps.jsonl", "firmware.json", "invariants.jsonl", "timeline.jsonl", "timeline.txt", "report.md", "summary.json"];
    for (const f of expectedFiles) {
      const full = join(okOut, f);
      assert.ok(existsSync(full), `缺少归档文件 ${f}`);
      const content = readFileSync(full, "utf8");
      assert.ok(!content.includes(fakeDeviceIp), `${f} 不得泄露真实设备 IP`);
      assert.ok(!content.includes(fakeSecret), `${f} 不得泄露密钥`);
      assert.ok(!content.includes(tempRoot), `${f} 不得泄露本机临时绝对路径`);
    }
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("L1 握手探测归类：含“若正在执行 SD 脱机作业”提示的超时文案归为未连通，真实占用仍归为正被占用", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l1-busy-classify-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const fakeDeviceIp = "198.51.100.43";
  writeFileSync(
    join(runtimeDir, "settings.json"),
    JSON.stringify({
      web_port: 9666,
      laser_verified_connection: {
        mode: "network",
        verified_at: 1700000000,
        fields: {
          connection_mode: "network",
          network_host: fakeDeviceIp,
          host: fakeDeviceIp,
          network_telnet_port: 23,
          telnet_port: 23,
        },
      },
    }),
    "utf8",
  );

  let nextCheckResponse = { status: 200, body: { success: true, result: { connected: false, summary: "" } } };
  let nextSafeActionResponse = {
    status: 200,
    body: { success: true, result: "设备状态: Idle", detail: "<Idle|MPos:0,0,0|Ov:100,100,100>" },
  };
  let safeActionHits = 0;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    req.resume();
    req.on("end", () => {
      if (req.method === "GET" && url.pathname === "/api/health") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { status: "ok" } }));
        return;
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { jobs: [], can_acknowledge_stop: true } }));
        return;
      }
      if (req.method === "GET" && url.pathname === "/api/ui/runtime-config") {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { connection: { default_mode: "network" } } }));
        return;
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        res.writeHead(nextCheckResponse.status, { "Content-Type": "application/json" });
        res.end(JSON.stringify(nextCheckResponse.body));
        return;
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        safeActionHits += 1;
        res.writeHead(nextSafeActionResponse.status, { "Content-Type": "application/json" });
        res.end(JSON.stringify(nextSafeActionResponse.body));
        return;
      }
      res.writeHead(404);
      res.end("{}");
    });
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  const runCase = (name, checkResponse, safeActionResponse = null) => {
    nextCheckResponse = checkResponse;
    nextSafeActionResponse = safeActionResponse || {
      status: 200,
      body: { success: true, result: "设备状态: Idle", detail: "<Idle|MPos:0,0,0|Ov:100,100,100>" },
    };
    return runReadOnlyCheck({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: join(tempRoot, `out-${name}`),
    });
  };

  try {
    // 1) 普通超时无响应（含括号条件提示“若正在执行 SD 脱机作业”/“如果设备正在执行任务”）-> 必须归类为“握手探测未连通设备”
    const timeoutSummary =
      `${fakeDeviceIp}:23 无 GRBL 响应: 3000ms 内未收到 GRBL 固件设置响应` +
      "（若机器刚上电重启请稍候重试；若正在执行 SD 脱机作业，固件会丢弃顺序指令，请先急停）";
    const timeoutRes = await runCase("timeout", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: timeoutSummary,
          attempts: [{ mode: "network", target: `${fakeDeviceIp}:23`, connected: false, laser_mode_ok: false, summary: timeoutSummary }],
        },
      },
    });
    assert.equal(timeoutRes.exitCode, 1);
    assert.equal(timeoutRes.summary.precheckBlocked, true);
    assert.equal(timeoutRes.summary.connected, false);
    assert.match(timeoutRes.summary.blockReason, /^握手探测未连通设备：.*无 GRBL 响应/);
    assert.doesNotMatch(timeoutRes.summary.blockReason, /设备连接正被占用/);

    const conditionalHintRes = await runCase("conditional-hint", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: "连接超时（如果设备正在执行任务，请先急停后重试）",
        },
      },
    });
    assert.equal(conditionalHintRes.exitCode, 1);
    assert.match(conditionalHintRes.summary.blockReason, /^握手探测未连通设备：/);
    assert.doesNotMatch(conditionalHintRes.summary.blockReason, /设备连接正被占用/);

    // 2) 真实在途任务占用（connection.rs ProbeOpenOutcome::Active，connected=true）-> 归类为“设备连接正被占用”
    const activeBusyRes = await runCase("active-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: true,
          summary: "设备正在执行任务 wf-live-9",
        },
      },
    });
    assert.equal(activeBusyRes.exitCode, 1);
    assert.equal(activeBusyRes.summary.precheckBlocked, true);
    assert.match(activeBusyRes.summary.blockReason, /^设备连接正被占用（设备正在执行任务 wf-live-9）/);

    // 3) 真实并发探测占用（connection.rs ProbeOpenOutcome::Busy）-> 归类为“设备连接正被占用”
    const probeBusyRes = await runCase("probe-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: `设备 ${fakeDeviceIp}:23 正在执行另一次连接探测或状态查询，请稍后重试`,
        },
      },
    });
    assert.equal(probeBusyRes.exitCode, 1);
    assert.equal(probeBusyRes.summary.precheckBlocked, true);
    assert.match(probeBusyRes.summary.blockReason, /^设备连接正被占用（.*正在执行另一次连接探测或状态查询/);

    // 4) 待确认停止任务占用（connection.rs ProbeOpenOutcome::Uncertain）-> 归类为“设备连接正被占用”
    const uncertainBusyRes = await runCase("uncertain-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: "设备存在待确认停止的任务 wf-stop-1，请先核实硬件停机或按急停后再探测",
        },
      },
    });
    assert.equal(uncertainBusyRes.exitCode, 1);
    assert.equal(uncertainBusyRes.summary.precheckBlocked, true);
    assert.match(uncertainBusyRes.summary.blockReason, /^设备连接正被占用（设备存在待确认停止的任务 wf-stop-1/);

    // 5) 带前缀 / 多行摘要的真实占用 -> 归类为“设备连接正被占用”
    const prefixedBusyRes = await runCase("prefixed-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: `网络探测受阻：设备 ${fakeDeviceIp}:23 正在执行另一次连接探测或状态查询，请稍后重试`,
        },
      },
    });
    assert.equal(prefixedBusyRes.exitCode, 1);
    assert.match(prefixedBusyRes.summary.blockReason, /^设备连接正被占用（网络探测受阻：.*正在执行另一次连接探测或状态查询/);

    const multilineBusyRes = await runCase("multiline-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: true,
          summary: "串口探测失败\n设备正在执行任务 wf-multiline-1",
        },
      },
    });
    assert.equal(multilineBusyRes.exitCode, 1);
    assert.match(multilineBusyRes.summary.blockReason, /^设备连接正被占用（串口探测失败\n设备正在执行任务 wf-multiline-1）/);

    // 6) 仅 result.attempts 携带占用摘要（connected=true 且 summary 为空；首条失败 + 次条并发占用）-> 归类为“设备连接正被占用”
    const attemptOnlyConnectedRes = await runCase("attempt-only-connected", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: true,
          summary: "",
          attempts: [
            {
              mode: "network",
              target: `${fakeDeviceIp}:23`,
              connected: true,
              laser_mode_ok: true,
              summary: "设备正在执行任务 wf-attempt-1",
            },
          ],
        },
      },
    });
    assert.equal(attemptOnlyConnectedRes.exitCode, 1);
    assert.equal(attemptOnlyConnectedRes.summary.precheckBlocked, true);
    assert.match(attemptOnlyConnectedRes.summary.blockReason, /^设备连接正被占用（设备正在执行任务 wf-attempt-1）/);

    const attemptSecondBusyRes = await runCase("attempt-second-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          summary: "网络 连接失败: connection refused",
          attempts: [
            {
              mode: "network",
              target: `${fakeDeviceIp}:23`,
              connected: false,
              laser_mode_ok: false,
              summary: "网络 连接失败: connection refused",
            },
            {
              mode: "serial",
              target: "mock-serial@115200",
              connected: false,
              laser_mode_ok: false,
              summary: "设备 mock-serial@115200 正在执行另一次连接探测或状态查询，请稍后重试",
            },
          ],
        },
      },
    });
    assert.equal(attemptSecondBusyRes.exitCode, 1);
    assert.equal(attemptSecondBusyRes.summary.precheckBlocked, true);
    assert.match(
      attemptSecondBusyRes.summary.blockReason,
      /^设备连接正被占用（设备 mock-serial@115200 正在执行另一次连接探测或状态查询，请稍后重试）/,
    );

    // 7) FluidNC error:120（“另一个通道正在运行作业”）-> 归类为“设备连接正被占用”
    const error120Res = await runCase("fluidnc-error-120", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: true,
          summary: `已连接 ${fakeDeviceIp}:23，但 error:120: 另一个通道正在运行作业（如 SD 卡任务或 WebUI 发起的加工）`,
        },
      },
    });
    assert.equal(error120Res.exitCode, 1);
    assert.equal(error120Res.summary.precheckBlocked, true);
    assert.match(error120Res.summary.blockReason, /^设备连接正被占用（.*error:120.*另一个通道正在运行作业/);

    // 8) 结构化 device_busy（detail.error_code / result.error_code）与字符串 detail 占用文案 -> 归类为“设备连接正被占用”
    const detailBusyRes = await runCase("detail-busy", {
      status: 409,
      body: {
        success: false,
        result: "设备忙，请稍后重试",
        detail: { error_code: "device_busy" },
      },
    });
    assert.equal(detailBusyRes.exitCode, 1);
    assert.equal(detailBusyRes.summary.precheckBlocked, true);
    assert.match(detailBusyRes.summary.blockReason, /^设备连接正被占用（设备忙，请稍后重试）/);

    const codeOnlyBusyRes = await runCase("code-only-busy", {
      status: 200,
      body: {
        success: true,
        result: {
          connected: false,
          error_code: "device_busy",
          summary: "",
        },
      },
    });
    assert.equal(codeOnlyBusyRes.exitCode, 1);
    assert.equal(codeOnlyBusyRes.summary.precheckBlocked, true);
    assert.match(codeOnlyBusyRes.summary.blockReason, /^设备连接正被占用（device_busy）/);

    const stringDetailBusyRes = await runCase("string-detail-busy", {
      status: 409,
      body: {
        success: false,
        result: "探测失败",
        detail: `设备 ${fakeDeviceIp}:23 正在执行另一次连接探测或状态查询，请稍后重试`,
      },
    });
    assert.equal(stringDetailBusyRes.exitCode, 1);
    assert.match(stringDetailBusyRes.summary.blockReason, /^设备连接正被占用（.*正在执行另一次连接探测或状态查询/);

    // 9) 畸形/边界非占用响应（result 为数组、空白 summary 且 success: false）-> 归类为“握手探测未连通设备”
    const arrayResultRes = await runCase("array-result", {
      status: 200,
      body: { success: true, result: [] },
    });
    assert.equal(arrayResultRes.exitCode, 1);
    assert.equal(arrayResultRes.summary.blockReason, "握手探测未连通设备：HTTP 200");

    const successFalseWhitespaceRes = await runCase("success-false-whitespace", {
      status: 200,
      body: { success: false, result: { connected: true, summary: "   " } },
    });
    assert.equal(successFalseWhitespaceRes.exitCode, 1);
    assert.equal(successFalseWhitespaceRes.summary.blockReason, "握手探测未连通设备：HTTP 200");

    assert.equal(safeActionHits, 0, "上述未连通或被占用场景均不应继续请求 /api/safe-action");

    // 10) 步骤 5 /api/safe-action(status) 收到待确认停止或 error:120 时同类占用统一拦截
    const connectedCheck = {
      status: 200,
      body: {
        success: true,
        result: {
          connected: true,
          soft_limits_enabled: true,
          homing_enabled: true,
          machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
          summary: `网络 握手成功 (${fakeDeviceIp}:23)`,
        },
      },
    };
    const statusUncertainRes = await runCase("status-uncertain", connectedCheck, {
      status: 409,
      body: {
        success: false,
        result: `设备 ${fakeDeviceIp}:23 存在待确认停止的任务 wf-stop-2，请先核实硬件停机或按急停`,
      },
    });
    assert.equal(statusUncertainRes.exitCode, 1);
    assert.equal(statusUncertainRes.summary.precheckBlocked, true);
    assert.match(statusUncertainRes.summary.blockReason, /^状态查询发现设备正忙或停机未确认（.*存在待确认停止的任务 wf-stop-2/);

    const statusError120Res = await runCase("status-error-120", connectedCheck, {
      status: 409,
      body: {
        success: false,
        result: "状态查询失败: error:120: 另一个通道正在运行作业",
      },
    });
    assert.equal(statusError120Res.exitCode, 1);
    assert.equal(statusError120Res.summary.precheckBlocked, true);
    assert.match(statusError120Res.summary.blockReason, /^状态查询发现设备正忙或停机未确认（状态查询失败: error:120: 另一个通道正在运行作业）/);
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("退出码规则与 L1 分析纯函数：安全类非 0、一般失败非 0、仅提示为 0", () => {
  assert.equal(computeExitCode({ safetyViolationCount: 1, errorViolationCount: 0, failedScenarios: 1 }), 2);
  assert.equal(computeExitCode({ safetyViolationCount: 0, errorViolationCount: 1, failedScenarios: 1 }), 1);
  assert.equal(computeExitCode({ safetyViolationCount: 0, errorViolationCount: 0, failedScenarios: 0, noticeCount: 3 }), 0);

  const clean = analyzeReadOnlySnapshot({
    probe: {
      connected: true,
      soft_limits_enabled: true,
      homing_enabled: true,
      identity: { firmware: "FluidNC", version: "v4.1.1", machine_name: "Demo" },
      machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
      summary: "握手成功",
    },
    statusReport: { state: "Idle", pins: "", ov: [100, 100, 100], raw: "<Idle|MPos:0,0,0|Ov:100,100,100>" },
    remembered: { machine_limits: { x_travel_mm: 300, y_travel_mm: 200 } },
  });
  assert.equal(clean.findings.length, 0);
});

test("L0 报告：安全类排在一般失败与提示之前，并彻底脱敏凭据/路径/非回环地址", () => {
  const fakeToken = ["sk", "FakeL0ReportSecret0123456789"].join("-");
  const fakeIp = "198.51.100.77";
  const fakeDir = "/tmp/moss-l0-fake-runtime-999";
  const md = buildSimReportMarkdown({
    runId: "sim-unit",
    profileName: "fluidnc-default",
    startedAtMs: 1700000000000,
    finishedAtMs: 1700000002500,
    summary: { passedScenarios: 1, totalScenarios: 2, passRate: 0.5, safetyViolationCount: 1, errorViolationCount: 1, noticeCount: 1 },
    redactOpts: { runtimeDir: fakeDir, redactDeviceAddresses: true, extraPaths: [fakeDir] },
    results: [
      {
        id: "sc_demo",
        category: "control",
        passed: false,
        durationMs: 120,
        safetyViolations: [
          {
            id: "homing_disabled_when_dollar22_zero",
            scenario: "sc_demo",
            severity: "safety",
            title: "$22=0 时禁用机械回零",
            message: `在 ${fakeDir} 连向 ${fakeIp} 发出了 $H token=${fakeToken}`,
            suspectedCode: "crates/laser-tools/src/lib.rs",
            evidence: { desktop_session: "0123456789abcdef0123456789abcdef", path: `${fakeDir}/x.gcode` },
          },
        ],
        errorViolations: [
          { id: "assert_err", scenario: "sc_demo", severity: "error", title: "一般失败项", message: "HTTP 500" },
        ],
        notices: [
          { id: "time_estimate_deviation", scenario: "sc_demo", severity: "info", title: "工时估算偏差", message: "偏差提示" },
        ],
      },
    ],
  });
  const safetyPos = md.indexOf("[安全]");
  const errorPos = md.indexOf("[失败]");
  const infoPos = md.indexOf("[提示]");
  assert.ok(safetyPos > 0 && errorPos > safetyPos && infoPos > errorPos, "报告问题须按 安全 > 失败 > 提示 排序");
  assert.ok(!md.includes(fakeToken), "报告不得泄露密钥");
  assert.ok(!md.includes(fakeIp), "报告不得泄露非回环 IP");
  assert.ok(!md.includes(fakeDir), "报告不得泄露本机绝对路径");
  assert.ok(!md.includes("0123456789abcdef0123456789abcdef"), "报告不得泄露桌面会话令牌");
});

test("两份 moss-host 都在时用最新编译的，不拿旧的 release 充数", () => {
  const root = mkdtempSync(join(tmpdir(), "moss-host-pick-"));
  try {
    const name = process.platform === "win32" ? "moss-host.exe" : "moss-host";
    const [release, debug] = ["release", "debug"].map((dir) => {
      mkdirSync(join(root, "target", dir), { recursive: true });
      const path = join(root, "target", dir, name);
      writeFileSync(path, "");
      return path;
    });
    utimesSync(release, 1000, 1000);
    utimesSync(debug, 2000, 2000);
    assert.equal(resolveHostBinary(root), debug);
    utimesSync(release, 3000, 3000);
    assert.equal(resolveHostBinary(root), release);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

let detectedHostBin = null;
try {
  detectedHostBin = resolveHostBinary();
} catch {
  detectedHostBin = null;
}

test("L0 归档齐全与脱敏（独立隔离 moss-host 实跑 2 个场景）", { skip: !detectedHostBin && "未构建 moss-host 二进制" }, async () => {
  const tempOut = mkdtempSync(join(tmpdir(), "moss-l0-archive-test-"));
  try {
    const { outDir, summary, exitCode } = await runLaserSimBench({
      scenarios: ["gen_text", "send_text_complete"],
      outDir: tempOut,
      hostBin: detectedHostBin,
    });
    assert.equal(outDir, tempOut);
    assert.equal(exitCode, 0);
    assert.equal(summary.passedScenarios, 2);
    assert.equal(summary.safetyViolationCount, 0);

    const expectedFiles = [
      "steps.jsonl",
      "serial.log",
      "invariants.jsonl",
      "timeline.jsonl",
      "timeline.txt",
      "report.md",
      "summary.json",
    ];
    for (const f of expectedFiles) {
      const full = join(tempOut, f);
      assert.ok(existsSync(full), `缺少 L0 归档文件 ${f}`);
      const text = readFileSync(full, "utf8");
      assert.ok(text.length > 0, `L0 归档文件 ${f} 不应为空`);
      assert.ok(!text.includes(tempOut), `${f} 不得泄露本机归档绝对路径`);
    }
    const gcodeFiles = readdirSync(join(tempOut, "gcode"));
    assert.ok(gcodeFiles.some((n) => n.endsWith(".gcode")), "gcode/ 须包含导出的 .gcode 副本");
    assert.ok(gcodeFiles.some((n) => n.endsWith(".sha256.json")), "gcode/ 须包含 .sha256.json 记录");
  } finally {
    rmSync(tempOut, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------
// 4. LB3: L2 空跑测试（检查器违规检测 + 预检非 0 退出 + 模拟器与假后端跑通）
// ---------------------------------------------------------------------------

test("LB3: checkDryRunStatusReports 能检出非零功率 S>0、超速、越界与非 Idle 终态，并放行合规记录", () => {
  const clean = checkDryRunStatusReports({
    reports: [
      "<Run|MPos:10.000,5.000,0.000|Bf:15,256|FS:900,0|Ov:100,100,100>",
      "<Run|MPos:20.000,10.000,0.000|Bf:15,256|FS:1800,0|Ov:200,100,100>",
      "<Idle|MPos:0.000,0.000,0.000|Bf:16,256|FS:0,0|Ov:100,100,100>",
    ],
    maxFeedMmMin: 2000,
    machineLimits: { x_travel_mm: 300, y_travel_mm: 200 },
  });
  assert.ok(clean.every((c) => c.status === "pass"), JSON.stringify(clean));

  const badPower = checkDryRunStatusReports({
    reports: [
      "<Run|MPos:10.000,5.000,0.000|FS:800,250|Ov:100,100,100>",
      "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>",
    ],
    maxFeedMmMin: 2000,
    machineLimits: { x_travel_mm: 300, y_travel_mm: 200 },
  });
  assert.equal(badPower.find((c) => c.id === "dryrun_laser_power_zero")?.status, "fail");
  assert.equal(badPower.find((c) => c.id === "dryrun_laser_power_zero")?.severity, "safety");

  const badFeed = checkDryRunStatusReports({
    reports: [
      "<Run|MPos:10.000,5.000,0.000|FS:2600,0|Ov:100,100,100>",
      "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>",
    ],
    maxFeedMmMin: 2000,
    machineLimits: { x_travel_mm: 300, y_travel_mm: 200 },
  });
  assert.equal(badFeed.find((c) => c.id === "dryrun_feed_within_limit")?.status, "fail");
  assert.equal(badFeed.find((c) => c.id === "dryrun_feed_within_limit")?.severity, "safety");

  const badTravelAndNotIdle = checkDryRunStatusReports({
    reports: ["<Run|MPos:350.000,10.000,0.000|FS:800,0|Ov:100,100,100>"],
    maxFeedMmMin: 2000,
    machineLimits: { x_travel_mm: 300, y_travel_mm: 200 },
  });
  assert.equal(badTravelAndNotIdle.find((c) => c.id === "dryrun_coords_within_travel")?.status, "fail");
  assert.equal(badTravelAndNotIdle.find((c) => c.id === "dryrun_idle_after_finish")?.status, "fail");
});

test("LB3: laser-dryrun-bench 预检失败非 0 退出，开启空跑后经模拟器+假后端完整跑通并带 X-Moss-Bench: dryrun", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-test-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const sim = await startGrblSimulator({
    profile: "fluidnc",
    initialMpos: [10, 10, 0],
    homingEnabled: true,
    ackDelayMs: 2,
  });

  let dryRunEnabled = false;
  let connected = true;
  const seenBenchHeaders = new Set();
  const wfState = new Map();
  let wfSeq = 0;

  // 轻量假后端：转发探测/状态与空跑运动到真实回环模拟器，验证 L2 脚本完整编排与预检
  const sendToSim = (rawLines) =>
    new Promise((resolvePromise, reject) => {
      const sock = net.createConnection({ host: "127.0.0.1", port: sim.port }, () => {
        let buf = "";
        let lastStatus = "<Idle|MPos:10.000,10.000,0.000|Bf:16,256|FS:0,0|Ov:100,100,100>";
        let idx = 0;
        const sendNext = () => {
          if (idx >= rawLines.length) {
            sock.end();
            resolvePromise(lastStatus);
            return;
          }
          sock.write(rawLines[idx]);
          idx += 1;
        };
        sock.on("data", (chunk) => {
          buf += chunk.toString("utf8");
          let nl;
          while ((nl = buf.indexOf("\n")) >= 0) {
            const line = buf.slice(0, nl).replace(/\r$/, "");
            buf = buf.slice(nl + 1);
            if (line.startsWith("<")) lastStatus = line;
            if (line === "ok" || line.startsWith("<")) sendNext();
          }
        });
        sendNext();
      });
      sock.once("error", reject);
    });

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (req.headers["x-moss-bench"]) seenBenchHeaders.add(String(req.headers["x-moss-bench"]));
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", async () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, {
          success: true,
          result: {
            laser_dry_run_enabled: dryRunEnabled,
            laser_bench_dry_run_enforced: true,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
            laser_dry_run_remaining_seconds: dryRunEnabled ? 3500 : 0,
          },
        });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        return reply(200, { success: true, result: { jobs: [] } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        if (!connected) {
          return reply(200, { success: true, result: { connected: false, summary: "设备未连接" } });
        }
        await sendToSim(["$$\n"]);
        return reply(200, {
          success: true,
          result: {
            connected: true,
            homing_enabled: true,
            soft_limits_enabled: true,
            machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
            summary: "网络握手成功",
          },
        });
      }
      if (req.method === "POST" && url.pathname === "/api/device/framing") {
        await sendToSim(["M5 S0 F1000\n", "G1 X20 Y10 F1000 S0\n", "G1 X0 Y0 F1000 S0\n"]);
        return reply(200, { success: true, result: { message: "走边框完成", job_id: "framing-1" } });
      }
      if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
        const id = `wf-l2-${++wfSeq}`;
        wfState.set(id, { workflow_id: id, status: "preview_ready" });
        return reply(200, { success: true, result: { workflow_id: id, status: "preview_ready" } });
      }
      if (req.method === "POST" && url.pathname === "/api/workflow") {
        const id = json.workflow_id;
        if (json.action === "confirm_send") {
          const st = await sendToSim(["M5 S0 F1000\n", "G1 X10 Y5 F1000 S0\n", "M5\n", "?"]);
          wfState.set(id, {
            workflow_id: id,
            status: "completed",
            send_result: { lines_sent: 3, total_lines: 3, last_status_report: st },
          });
          return reply(200, { success: true, result: wfState.get(id) });
        }
        if (json.action === "cancel") {
          const cur = wfState.get(id) || { workflow_id: id };
          cur.status = "cancelled";
          cur.send_result = { lines_sent: 1, total_lines: 3, can_resume: true, resumable_from_line: 1 };
          wfState.set(id, cur);
          return reply(200, { success: true, result: cur });
        }
        if (json.action === "resume") {
          const st = await sendToSim(["M5 S0 F1000\n", "G1 X15 Y5 F1000 S0\n", "M5\n", "?"]);
          wfState.set(id, {
            workflow_id: id,
            status: "completed",
            send_result: { lines_sent: 3, total_lines: 3, last_status_report: st },
          });
          return reply(200, { success: true, result: wfState.get(id) });
        }
        return reply(200, { success: true, result: wfState.get(id) || { status: "completed" } });
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        if (json.action === "status") {
          const st = await sendToSim(["?"]);
          return reply(200, { success: true, result: "设备状态: Idle", detail: st });
        }
        if (json.action === "feed_override_plus_10" && wfSeq === 0) {
          return reply(400, { success: false, result: "当前没有运行中任务", detail: "no_active_job" });
        }
        if (json.action === "feed_override_plus_10" && wfState.size === 2) {
          return reply(400, { success: false, result: "当前没有运行中任务", detail: "no_active_job" });
        }
        if (json.action === "relative_move") {
          await sendToSim(["M5 S0 F1000\n", "G91\n", "G1 X2 Y2 F1000 S0\n", "G90\n"]);
          return reply(200, { success: true, result: "移动完成" });
        }
        if (json.action === "absolute_move") {
          await sendToSim(["M5 S0 F1000\n", "G90\n", "G1 X0 Y0 F1000 S0\n"]);
          return reply(200, { success: true, result: "回原点完成" });
        }
        if (json.action === "home") {
          await sendToSim(["$H\n"]);
          return reply(200, { success: true, result: "回零完成" });
        }
        return reply(200, { success: true, result: "ok" });
      }
      reply(404, { success: false });
    });
  });

  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  const logs = [];
  try {
    // 1) 空跑开关关闭 -> 预检失败，非 0 退出
    const resOff = await runDryRunBench({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: join(tempRoot, "out-off"),
      host: "127.0.0.1",
      telnetPort: sim.port,
      log: (m) => logs.push(m),
    });
    assert.notEqual(resOff.exitCode, 0);
    assert.equal(resOff.summary.precheckBlocked, true);
    assert.equal(sim.connections.length, 0, "空跑关闭时不得连接设备");

    // 2) 开启空跑但设备未连接 -> 预检失败，非 0 退出
    dryRunEnabled = true;
    connected = false;
    const resNoConn = await runDryRunBench({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: join(tempRoot, "out-noconn"),
      host: "127.0.0.1",
      telnetPort: sim.port,
      log: (m) => logs.push(m),
    });
    assert.notEqual(resNoConn.exitCode, 0);
    assert.equal(resNoConn.summary.precheckBlocked, true);

    // 3) 开启空跑 + 已连接 -> 完整跑通，打印开跑提示，带 X-Moss-Bench: dryrun，归档齐全
    connected = true;
    const okOut = join(tempRoot, "out-ok");
    const resOk = await runDryRunBench({
      url: `http://127.0.0.1:${port}`,
      runtimeDir,
      outDir: okOut,
      host: "127.0.0.1",
      telnetPort: sim.port,
      log: (m) => logs.push(m),
    });
    assert.equal(resOk.exitCode, 0, JSON.stringify(resOk.summary));
    assert.ok(seenBenchHeaders.has("dryrun"), "所有 L2 请求须携带 X-Moss-Bench: dryrun");
    assert.ok(
      logs.some((m) => m.includes("机器将以不出光、限速方式运动，请确认机器旁有人")),
      "开跑前须打印在场提示",
    );
    for (const f of ["steps.jsonl", "status-reports.jsonl", "invariants.jsonl", "timeline.jsonl", "timeline.txt", "report.md", "summary.json"]) {
      const full = join(okOut, f);
      assert.ok(existsSync(full), `缺少 L2 归档文件 ${f}`);
      const content = readFileSync(full, "utf8");
      assert.ok(!content.includes(tempRoot), `${f} 不得泄露本机临时绝对路径`);
    }
  } finally {
    await new Promise((r) => server.close(r));
    await sim.close();
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("LB3: laser-dryrun-bench 未传 CLI 端口与连接参数时读取 settings.json 的 web_port 与记住的串口连接，归档脱敏串口名", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-remembered-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const fakeSerialPort = "COM251";
  const checkBodies = [];
  const safeBodies = [];
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, {
          success: true,
          result: {
            laser_dry_run_enabled: true,
            laser_bench_dry_run_enforced: true,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
            laser_dry_run_remaining_seconds: 3500,
          },
        });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        return reply(200, { success: true, result: { jobs: [] } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        checkBodies.push(json);
        return reply(200, {
          success: true,
          result: {
            connected: json.port === fakeSerialPort,
            homing_enabled: true,
            soft_limits_enabled: true,
            machine_limits: { x_travel_mm: 300, y_travel_mm: 300 },
            summary: `串口握手成功 (${fakeSerialPort}@115200)`
          },
        });
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        safeBodies.push(json);
        if (json.action === "home") {
          return reply(200, {
            success: true,
            result: "机械回零完成",
          });
        }
        return reply(200, {
          success: true,
          result: "设备状态: Idle",
          detail: "<Idle|MPos:0.000,0.000,0.000|Bf:15,128|FS:0,0|Ov:100,100,100>",
        });
      }
      return reply(404, { success: false });
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const port = server.address().port;
  writeFileSync(
    join(runtimeDir, "settings.json"),
    JSON.stringify({
      web_port: port,
      laser_verified_connection: {
        mode: "serial",
        verified_at: 1700000000,
        fields: {
          connection_mode: "serial",
          port: fakeSerialPort,
          baudrate: 115200,
        },
      },
    }),
    "utf8",
  );
  try {
    const outDir = join(tempRoot, "out-remembered");
    const res = await runDryRunBench({
      runtimeDir,
      outDir,
      scenarios: ["dryrun_home"],
      log: () => {},
    });
    assert.equal(res.exitCode, 0, JSON.stringify(res.summary));
    assert.equal(checkBodies.length, 1);
    assert.equal(checkBodies[0].connection_mode, "serial");
    assert.equal(checkBodies[0].port, fakeSerialPort);
    assert.equal(checkBodies[0].baudrate, 115200);
    assert.ok(safeBodies.length >= 1 && safeBodies.every((b) => b.port === fakeSerialPort));
    const stepsText = readFileSync(join(outDir, "steps.jsonl"), "utf8");
    assert.ok(!stepsText.includes(fakeSerialPort), "归档不得泄露真实串口名");
  } finally {
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("r140: laser-dryrun-bench 严格校验 CLI 参数、0 执行场景非 0 退出，并在 dry_run_required 时立即中止写报告首部", async () => {
  const { execFile } = await import("node:child_process");
  const { promisify } = await import("node:util");
  const execFileAsync = promisify(execFile);
  const dryrunScript = fileURLToPath(new URL("../laser-bench/laser-dryrun-bench.mjs", import.meta.url));

  // 1) 不认识的参数、缺值的 --scenario、不存在的场景名全部直接抛错
  assert.throws(() => parseDryRunCliArgs(["--unknown-flag"]), /不认识的参数|未知/);
  assert.throws(() => parseDryRunCliArgs(["positional-typo"]), /不认识的参数|未知/);
  assert.throws(() => parseDryRunCliArgs(["--scenario"]), /--scenario.*缺|缺少/);
  assert.throws(() => parseDryRunCliArgs(["--scenario", "--port", "9666"]), /--scenario.*缺|缺少/);
  assert.throws(() => parseDryRunCliArgs(["--scenario", ""]), /--scenario.*缺|缺少/);
  assert.throws(() => parseDryRunCliArgs(["--scenario", "no_such_scenario"]), /不存在的场景/);

  // 2) CLI 子进程传入非法参数直接非 0 退出且不碰后端/设备
  let cliHits = 0;
  const guardServer = http.createServer((req, res) => {
    cliHits += 1;
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ success: true, result: {} }));
  });
  await new Promise((r) => guardServer.listen(0, "127.0.0.1", r));
  const guardPort = guardServer.address().port;
  try {
    for (const badArgs of [
      ["--url", `http://127.0.0.1:${guardPort}`, "--bogus"],
      ["--url", `http://127.0.0.1:${guardPort}`, "--scenario"],
      ["--url", `http://127.0.0.1:${guardPort}`, "--scenario", "does_not_exist"],
    ]) {
      let failed = null;
      try {
        await execFileAsync(process.execPath, [dryrunScript, ...badArgs], { encoding: "utf8" });
      } catch (err) {
        failed = err;
      }
      assert.ok(failed && failed.code !== 0, `非法参数 ${badArgs.join(" ")} 必须非 0 退出`);
    }
    assert.equal(cliHits, 0, "参数校验失败绝不得向后端或设备发出任何请求");
  } finally {
    await new Promise((r) => guardServer.close(r));
  }

  // 3) 执行场景数为 0（如仅选 dryrun_home 且固件 $22=0 被跳过）不得退出 0
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-r140-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  let mode = "zero_executed";
  const seenRoutesAfterDryRunOff = [];
  let sawDryRunRequired = false;
  const mockServer = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (sawDryRunRequired) {
        seenRoutesAfterDryRunOff.push(`${req.method} ${url.pathname} ${json.action || ""}`.trim());
      }
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, {
          success: true,
          result: {
            laser_dry_run_enabled: true,
            laser_bench_dry_run_enforced: true,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
          },
        });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        return reply(200, { success: true, result: { jobs: [] } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        return reply(200, {
          success: true,
          result: {
            connected: true,
            homing_enabled: mode === "zero_executed" ? false : true,
            machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
            summary: "握手成功",
          },
        });
      }
      if (req.method === "POST" && url.pathname === "/api/device/framing") {
        return reply(200, { success: true, result: { message: "走边框完成", job_id: "framing-1" } });
      }
      if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
        return reply(200, { success: true, result: { workflow_id: "wf-midway-1", status: "preview_ready" } });
      }
      if (req.method === "POST" && url.pathname === "/api/workflow" && json.action === "confirm_send") {
        sawDryRunRequired = true;
        return reply(409, {
          success: false,
          result: "空跑模式未开启或已到期，已拒绝发送",
          detail: { error_code: "dry_run_required" },
        });
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action" && json.action === "status") {
        return reply(200, {
          success: true,
          result: "设备状态: Idle",
          detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>",
        });
      }
      return reply(200, { success: true, result: {} });
    });
  });
  await new Promise((r) => mockServer.listen(0, "127.0.0.1", r));
  const mockPort = mockServer.address().port;
  try {
    const zeroRes = await runDryRunBench({
      url: `http://127.0.0.1:${mockPort}`,
      runtimeDir,
      outDir: join(tempRoot, "out-zero"),
      host: "127.0.0.1",
      telnetPort: 23,
      scenarios: ["dryrun_home"],
      log: () => {},
    });
    assert.equal(zeroRes.summary.totalScenarios, 0);
    assert.notEqual(zeroRes.exitCode, 0, "执行场景数为 0 时绝不得退出 0");

    // 4) 后端在第二个场景返回 409 dry_run_required：立即中止余下场景，报告首部写明“空跑中途关闭，未继续”
    mode = "midway_off";
    const midwayOut = join(tempRoot, "out-midway");
    const midwayRes = await runDryRunBench({
      url: `http://127.0.0.1:${mockPort}`,
      runtimeDir,
      outDir: midwayOut,
      host: "127.0.0.1",
      telnetPort: 23,
      log: () => {},
    });
    assert.notEqual(midwayRes.exitCode, 0, "空跑中途关闭必须非 0 退出");
    assert.equal(midwayRes.summary.dryRunClosedMidway, true);
    for (const reqLine of seenRoutesAfterDryRunOff) {
      const isStopOrReadonly =
        reqLine.startsWith("GET /api/jobs/stop-targets") ||
        reqLine.startsWith("POST /api/safe-action stop_framing") ||
        reqLine.startsWith("POST /api/safe-action status") ||
        reqLine.startsWith("POST /api/workflow cancel") ||
        reqLine.startsWith("POST /api/workflow status");
      assert.ok(
        isStopOrReadonly,
        `收到 dry_run_required 后只允许停止类与只读状态请求，禁止：${reqLine}`,
      );
    }
    const ranIds = midwayRes.scenarioResults.map((r) => r.id);
    assert.deepEqual(
      ranIds,
      ["dryrun_framing", "dryrun_text_small"],
      `收到 dry_run_required 后应立即中止余下场景，实际运行：${ranIds.join(", ")}`,
    );
    const reportMd = readFileSync(join(midwayOut, "report.md"), "utf8");
    const headerSlice = reportMd.split("## 场景结果总览")[0];
    assert.ok(
      headerSlice.includes("空跑中途关闭，未继续"),
      `报告首部必须写明“空跑中途关闭，未继续”，实际首部：\n${headerSlice}`,
    );
  } finally {
    await new Promise((r) => mockServer.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("r140 续修 #2: 中止时只对本脚本启动的作业发 stop_framing / cancel，停不掉时醒目标注“机器可能仍在运动，请人工确认”", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-cleanup-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });

  const createMockBackend = ({ scenarioMode, completeOnCancel = false }) => {
    const postAbortCalls = [];
    let aborted = false;
    let framingState = null; // null | "running" | "unknown"
    let framingRelease = null;
    let ownedWfId = null;
    let wfStatus = "preview_ready";
    let wfStopTargetState = null; // null | "running" | "unknown"
    const foreignJobId = "wf-foreign-other-user";

    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (aborted) {
          postAbortCalls.push({
            method: req.method,
            route: url.pathname,
            action: json.action || null,
            job_id: json.job_id || null,
            workflow_id: json.workflow_id || null,
          });
        }
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, {
            success: true,
            result: {
              laser_dry_run_enabled: true,
              laser_bench_dry_run_enforced: true,
              dry_run_max_feed_mm_min: 2000,
              laser_dry_run_effective_max_feed_mm_min: 1000,
            },
          });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          const jobs = [];
          if (framingState) {
            jobs.push({ job_id: "framing-owned-1", target: "127.0.0.1:23", state: framingState });
          }
          if (wfStopTargetState && ownedWfId) {
            jobs.push({ job_id: ownedWfId, target: "127.0.0.1:23", state: wfStopTargetState });
          }
          // 模拟外部任务在测试开始后出现（绝不能被本脚本清理碰到）
          if (aborted) {
            jobs.push({ job_id: foreignJobId, target: "192.168.1.99:23", state: "running" });
          }
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, {
            success: true,
            result: {
              connected: true,
              homing_enabled: true,
              machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
              summary: "握手成功",
            },
          });
        }
        if (req.method === "POST" && url.pathname === "/api/device/framing") {
          framingState = "running";
          framingRelease = (code, payload) => {
            reply(code, payload);
          };
          return;
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          ownedWfId = "wf-owned-override-1";
          wfStatus = "preview_ready";
          wfStopTargetState = null;
          return reply(200, { success: true, result: { workflow_id: ownedWfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") {
            wfStatus = "sending";
            wfStopTargetState = "running";
            return reply(200, { success: true, result: { workflow_id: json.workflow_id, status: "sending" } });
          }
          if (json.action === "cancel") {
            if (scenarioMode === "cancel_fails") {
              return reply(500, { success: false, result: "串口写入失败，未能取消" });
            }
            if (completeOnCancel) {
              // 任务恰好在取消前正常跑完，按真实后端语义清除 stop-targets
              wfStatus = "completed";
              wfStopTargetState = null;
            } else {
              // 真实后端契约（send.rs:888）：cancelled 作业从 active_jobs 迁入 uncertain_jobs（stop-targets state="unknown"）
              wfStatus = "cancelled";
              wfStopTargetState = "unknown";
            }
            return reply(200, { success: true, result: { workflow_id: json.workflow_id, status: wfStatus } });
          }
          if (json.action === "status") {
            const sendResult =
              wfStatus === "completed"
                ? { success: true, running: false, phase: "completed", lines_sent: 10, total_lines: 10 }
                : { success: false, running: wfStatus === "sending", cancelled: wfStatus === "cancelled", lines_sent: 1, total_lines: 10 };
            return reply(200, {
              success: true,
              result: {
                workflow_id: json.workflow_id,
                status: wfStatus,
                send_result: sendResult,
              },
            });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, {
              success: true,
              result: "设备状态: Idle",
              detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>",
            });
          }
          if (json.action === "pause") {
            return reply(200, { success: true, result: "已暂停" });
          }
          if (json.action === "resume" && scenarioMode === "framing_resume_409") {
            aborted = true;
            return reply(409, {
              success: false,
              result: "空跑已关闭",
              detail: { error_code: "dry_run_required" },
            });
          }
          if (json.action === "stop_framing") {
            // 真实后端契约：stop_framing 后走边框转入 uncertain_jobs（stop-targets state="unknown"）
            framingState = "unknown";
            if (framingRelease) {
              const release = framingRelease;
              framingRelease = null;
              release(409, {
                success: false,
                result: "走边框已停止",
                detail: { error_code: "framing_cancelled" },
              });
            }
            return reply(200, { success: true, result: "已停止走边框" });
          }
          if (json.action === "feed_override_plus_10") {
            if (!ownedWfId) {
              return reply(400, { success: false, result: "没有运行中任务", detail: "no_active_job" });
            }
            aborted = true;
            return reply(409, {
              success: false,
              result: "空跑已关闭",
              detail: { error_code: "dry_run_required" },
            });
          }
        }
        return reply(404, { success: false });
      });
    });
    return {
      server,
      getPostAbortCalls: () => postAbortCalls,
      getForeignJobId: () => foreignJobId,
      forceClosePending: () => {
        if (framingRelease) {
          const r = framingRelease;
          framingRelease = null;
          r(409, { success: false, result: "closed" });
        }
      },
    };
  };

  // A) 走边框暂停后 resume 遇 409 dry_run_required：只对 framing-owned-1 发 stop_framing，绝不碰外部任务或发运动请求；
  //    真实后端将 stop_framing 转入 stop-targets(unknown)，脚本必须如实标未确认停稳
  {
    const mock = createMockBackend({ scenarioMode: "framing_resume_409" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    const port = mock.server.address().port;
    try {
      const outDir = join(tempRoot, "out-framing-stop");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_framing", "dryrun_jog_and_return_origin"],
        cleanupTimeoutMs: 1500,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(res.summary.dryRunClosedMidway, true);
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false, JSON.stringify(res.summary.cleanup));
      const calls = mock.getPostAbortCalls();
      assert.ok(
        calls.some((c) => c.route === "/api/safe-action" && c.action === "stop_framing" && c.job_id === "framing-owned-1"),
        `暂停的走边框必须发 stop_framing 收尾，实际：${JSON.stringify(calls)}`,
      );
      assert.ok(
        calls.every((c) => c.job_id !== mock.getForeignJobId() && c.workflow_id !== mock.getForeignJobId()),
        `绝不能触碰外部任务，实际：${JSON.stringify(calls)}`,
      );
      for (const c of calls) {
        const allowed =
          (c.method === "GET" && c.route === "/api/jobs/stop-targets") ||
          (c.route === "/api/safe-action" && (c.action === "stop_framing" || c.action === "status")) ||
          (c.route === "/api/workflow" && (c.action === "cancel" || c.action === "status"));
        assert.ok(allowed, `中止后只允许停止类与只读状态请求，禁止：${JSON.stringify(c)}`);
      }
      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(reportMd.includes("空跑中途关闭，未继续"), reportMd);
      assert.ok(reportMd.includes("framing-owned-1"), reportMd);
      assert.ok(reportMd.includes("机器可能仍在运动，请人工确认"), reportMd);
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // B) 倍率场景 confirm_send 成功后倍率遇 409 dry_run_required：只对本脚本启动的 wf-owned-override-1 发 cancel；
  //    按真实后端契约 cancel 后进 stop-targets(unknown)，不得误报已停稳，必须醒目提示人工确认
  {
    const mock = createMockBackend({ scenarioMode: "override_409" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    const port = mock.server.address().port;
    try {
      const outDir = join(tempRoot, "out-override-cancel");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_live_override"],
        cleanupTimeoutMs: 1500,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      const calls = mock.getPostAbortCalls();
      assert.ok(
        calls.some((c) => c.route === "/api/workflow" && c.action === "cancel" && c.workflow_id === "wf-owned-override-1"),
        `倍率场景运行中任务必须发 cancel，实际：${JSON.stringify(calls)}`,
      );
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false, JSON.stringify(res.summary.cleanup));
      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(reportMd.includes("wf-owned-override-1"), reportMd);
      assert.ok(reportMd.includes("机器可能仍在运动，请人工确认"), reportMd);
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // C) 取消失败/停不掉：报告必须醒目写明“机器可能仍在运动，请人工确认”，不得写成已停止
  {
    const mock = createMockBackend({ scenarioMode: "cancel_fails" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    const port = mock.server.address().port;
    try {
      const outDir = join(tempRoot, "out-cancel-fail");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_live_override"],
        cleanupTimeoutMs: 300,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false, JSON.stringify(res.summary.cleanup));
      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(
        reportMd.includes("机器可能仍在运动，请人工确认"),
        `停不掉必须醒目提示“机器可能仍在运动，请人工确认”，实际：\n${reportMd}`,
      );
      assert.ok(
        !reportMd.includes("已停止并确认结束"),
        `停不掉绝不得写成已停止，实际：\n${reportMd}`,
      );
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // D) 场景中途抛非 dry_run_required 异常时，也必须对本脚本已启动的作业发 cancel 清理；
  //    仅当 stop-targets 确认清空且终态为 completed 时才算 confirmedStopped=true
  {
    const mock = createMockBackend({ scenarioMode: "override_409", completeOnCancel: true });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    const port = mock.server.address().port;
    let cancelSeen = false;
    const wrappedFetch = async (url, init) => {
      const bodyObj = init?.body ? JSON.parse(init.body) : {};
      if (String(url).endsWith("/api/workflow") && bodyObj.action === "cancel" && bodyObj.workflow_id === "wf-owned-override-1") {
        cancelSeen = true;
      }
      return fetch(url, init);
    };
    let overrideCalls = 0;
    const throwingFetch = async (url, init) => {
      const bodyObj = init?.body ? JSON.parse(init.body) : {};
      if (String(url).endsWith("/api/safe-action") && bodyObj.action === "feed_override_plus_10") {
        overrideCalls += 1;
        if (overrideCalls >= 2) {
          throw new Error("simulated network reset");
        }
      }
      return wrappedFetch(url, init);
    };
    try {
      const outDir = join(tempRoot, "out-exception-cleanup");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_live_override"],
        fetchImpl: throwingFetch,
        cleanupTimeoutMs: 1500,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(cancelSeen, true, "脚本中途异常也必须对本脚本已启动的作业发 cancel 清理");
      assert.equal(res.summary.cleanup?.allConfirmedStopped, true, JSON.stringify(res.summary.cleanup));
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // E) 停止后查不到真实状态（接口报错 / 后端标记 unknown 待人工确认）时，不得写成已停止，也不得继续后面的运动场景
  for (const [label, stopTargets] of [
    ["stop-targets-500", { status: 500, body: { success: false, result: "内部错误" } }],
    ["state-unknown", { status: 200, body: { success: true, result: { jobs: [{ job_id: "framing-owned-1", target: "127.0.0.1:23", state: "unknown" }] } } }],
  ]) {
    const mock = createMockBackend({ scenarioMode: "framing_resume_409" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    let stopSent = false;
    const fetchImpl = async (url, init) => {
      if (stopSent && String(url).endsWith("/api/jobs/stop-targets")) {
        return new Response(JSON.stringify(stopTargets.body), { status: stopTargets.status });
      }
      if (init?.body && JSON.parse(init.body).action === "stop_framing") stopSent = true;
      return fetch(url, init);
    };
    try {
      const outDir = join(tempRoot, `out-${label}`);
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${mock.server.address().port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_framing"],
        fetchImpl,
        cleanupTimeoutMs: 300,
        log: () => {},
      });
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false, `${label}：${JSON.stringify(res.summary.cleanup)}`);
      assert.ok(readFileSync(join(outDir, "report.md"), "utf8").includes("机器可能仍在运动，请人工确认"), label);
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // F) 前一个场景异常清理后：若已进入中止清理锁，绝不得再启动后面的运动场景（无论取消成败）
  for (const firstCancelFails of [false, true]) {
    const mock = createMockBackend({ scenarioMode: "override_409" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    let sends = 0;
    let cancels = 0;
    let statusTripped = false;
    const fetchImpl = async (url, init) => {
      const action = init?.body ? JSON.parse(init.body).action : null;
      if (action === "confirm_send") sends += 1;
      if (action === "cancel") {
        cancels += 1;
        if (firstCancelFails) return new Response(JSON.stringify({ success: false, result: "未能取消" }), { status: 500 });
      }
      if (action === "status" && String(url).endsWith("/api/workflow") && sends === 1 && !statusTripped) {
        statusTripped = true;
        throw new Error("simulated network reset");
      }
      return fetch(url, init);
    };
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${mock.server.address().port}`,
        runtimeDir,
        outDir: join(tempRoot, `out-second-cleanup-${firstCancelFails}`),
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_text_small", "dryrun_live_override"],
        fetchImpl,
        cleanupTimeoutMs: 300,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(sends, 1, "触发异常清理锁后绝不得再启动后面的运动场景");
      assert.equal(cancels, 1, "必须对已启动的第一个作业发 cancel");
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false);
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  // G) confirm_send 已到达后端但回包丢失时，作业可能已启动，也必须清理
  {
    const mock = createMockBackend({ scenarioMode: "override_409" });
    await new Promise((r) => mock.server.listen(0, "127.0.0.1", r));
    let cancelled = false;
    const fetchImpl = async (url, init) => {
      const action = init?.body ? JSON.parse(init.body).action : null;
      if (action === "cancel") cancelled = true;
      const res = await fetch(url, init);
      if (action === "confirm_send") throw new Error("simulated lost response");
      return res;
    };
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${mock.server.address().port}`,
        runtimeDir,
        outDir: join(tempRoot, "out-lost-send-response"),
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_text_small"],
        fetchImpl,
        cleanupTimeoutMs: 300,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(cancelled, true, "发送回包丢失时也必须对该作业发 cancel");
    } finally {
      mock.forceClosePending();
      mock.server.closeAllConnections?.();
      await new Promise((r) => mock.server.close(r));
    }
  }

  rmSync(tempRoot, { recursive: true, force: true });
});

test("M1: 新 L2 脚本连旧版 MOSS（缺 laser_bench_dry_run_enforced 或为 false）直接预检阻断，提示更新 MOSS，零运动请求", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m1-old-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });

  for (const [label, capabilityField] of [
    ["missing", undefined],
    ["false", false],
  ]) {
    const motionOrProbeHits = [];
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      req.resume();
      req.on("end", () => {
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          const result = {
            version: "0.6.0-old",
            laser_connected: true,
            laser_dry_run_enabled: true,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
          };
          if (capabilityField !== undefined) {
            result.laser_bench_dry_run_enforced = capabilityField;
          }
          res.writeHead(200, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ success: true, result }));
          return;
        }
        motionOrProbeHits.push(`${req.method} ${url.pathname}`);
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ success: true, result: { jobs: [], connected: true } }));
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const port = server.address().port;
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${port}`,
        runtimeDir,
        outDir: join(tempRoot, `out-${label}`),
        host: "127.0.0.1",
        telnetPort: 23,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0, `${label}: 连旧版 MOSS 绝不得退出 0`);
      assert.equal(res.summary.precheckBlocked, true, `${label}: 必须在预检直接阻断`);
      assert.match(
        res.summary.precheckReason || "",
        /请先更新\s*MOSS/,
        `${label}: 阻断原因必须提示更新 MOSS，实际：${res.summary.precheckReason}`,
      );
      assert.deepEqual(
        motionOrProbeHits,
        [],
        `${label}: 预检阻断后绝不得发出任何设备探测或运动类请求，实际：${motionOrProbeHits.join(", ")}`,
      );
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }
  rmSync(tempRoot, { recursive: true, force: true });
});

test("M2: 取消/失败作业按真实后端契约（stop-targets 与 send_result.phase=result_unknown）判定停稳，未停稳则禁止后续场景", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m2-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });

  // M2a: 清理 cancel 后后端按真实契约把作业放进 stop-targets(state=unknown) 或 send_result.phase="result_unknown"（无 result_unknown 布尔字段）
  // 场景 3（dryrun_cancel_and_resume）在 resume 遇 409 dry_run_required 后触发清理，必须判未停稳且禁止场景 4（dryrun_jog_and_return_origin）运行
  for (const variant of ["stop_targets_unknown", "phase_result_unknown", "stop_targets_missing_jobs"]) {
    let wfId = null;
    let wfStatus = "preview_ready";
    let inStopTargets = false;
    let jogHits = 0;
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, {
            success: true,
            result: {
              laser_dry_run_enabled: true,
              laser_bench_dry_run_enforced: true,
              dry_run_max_feed_mm_min: 2000,
              laser_dry_run_effective_max_feed_mm_min: 1000,
            },
          });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          if (inStopTargets && variant === "stop_targets_missing_jobs") {
            return reply(200, { success: true, result: {} });
          }
          const jobs =
            inStopTargets && variant === "stop_targets_unknown"
              ? [{ job_id: wfId, target: "127.0.0.1:23", state: "unknown" }]
              : [];
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, {
            success: true,
            result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" },
          });
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          wfId = `wf-m2-${variant}`;
          wfStatus = "preview_ready";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") {
            wfStatus = "sending";
            inStopTargets = true;
            return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
          }
          if (json.action === "cancel") {
            wfStatus = variant === "phase_result_unknown" ? "failed" : "cancelled";
            return reply(200, { success: true, result: { workflow_id: wfId, status: wfStatus } });
          }
          if (json.action === "resume") {
            return reply(409, { success: false, result: "空跑已关闭", detail: { error_code: "dry_run_required" } });
          }
          if (json.action === "status") {
            if (wfStatus === "sending") {
              return reply(200, { success: true, result: { workflow_id: wfId, status: "sending", send_result: { lines_sent: 6, total_lines: 20 } } });
            }
            const sendResult =
              variant === "phase_result_unknown"
                ? { success: false, running: false, phase: "result_unknown", lines_sent: 6, total_lines: 20, can_resume: true, resumable_from_line: 3 }
                : { success: false, running: false, cancelled: true, lines_sent: 6, total_lines: 20, can_resume: true, resumable_from_line: 3 };
            return reply(200, { success: true, result: { workflow_id: wfId, status: wfStatus, send_result: sendResult } });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>" });
          }
          if (json.action === "relative_move") {
            jogHits += 1;
            return reply(200, { success: true, result: "ok" });
          }
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const outDir = join(tempRoot, `out-${variant}`);
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_cancel_and_resume", "dryrun_jog_and_return_origin"],
        cleanupTimeoutMs: 250,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0, variant);
      assert.equal(
        res.summary.cleanup?.allConfirmedStopped,
        false,
        `${variant} 绝不能判为已停稳：${JSON.stringify(res.summary.cleanup)}`,
      );
      assert.equal(jogHits, 0, `${variant}: 未停稳时绝不得继续运行后续运动场景`);
      const md = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(md.includes("机器可能仍在运动，请人工确认"), `${variant}: 报告必须醒目告警\n${md}`);
      assert.ok(!md.includes("已停止并确认结束"), `${variant}: 不得写成已停止\n${md}`);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  // M2b: 正常运行中的场景（如 dryrun_text_small）终态为 failed 且停留在 stop-targets(state=unknown) 时，
  // 不得删登记，必须判未停稳并停止后续场景（dryrun_jog_and_return_origin 不得运行）
  {
    let wfId = null;
    let wfFailedInStopTargets = false;
    let jogHits = 0;
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, {
            success: true,
            result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 },
          });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          const jobs = wfFailedInStopTargets ? [{ job_id: wfId, target: "127.0.0.1:23", state: "unknown" }] : [];
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          wfId = "wf-m2b-failed";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") {
            wfFailedInStopTargets = true;
            return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
          }
          if (json.action === "status") {
            return reply(200, {
              success: true,
              result: {
                workflow_id: wfId,
                status: "failed",
                send_result: { success: false, running: false, lines_sent: 2, total_lines: 10, error: "模拟掉线" },
              },
            });
          }
          if (json.action === "cancel") {
            return reply(200, { success: true, result: { workflow_id: wfId, status: "failed" } });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>" });
          }
          if (json.action === "relative_move") {
            jogHits += 1;
            return reply(200, { success: true, result: "ok" });
          }
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const outDir = join(tempRoot, "out-m2b-failed");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_text_small", "dryrun_jog_and_return_origin"],
        cleanupTimeoutMs: 250,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(jogHits, 0, "前一个作业失败留在 stop-targets(unknown) 时，绝不得再跑后续点动场景");
      const md = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(md.includes("机器可能仍在运动，请人工确认"), `必须醒目标注未停稳\n${md}`);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  rmSync(tempRoot, { recursive: true, force: true });
});

test("M3: 走边框请求超时/断线不丢登记，按差集+目标唯一认领并停止，归属不明时绝不误停他人作业", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m3-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });

  // M3a: POST /api/device/framing 发出后断线/超时（尚未识别 job_id），后端实际已启动 framing-new-1（目标匹配）-> 清理必须找到它并发 stop_framing
  {
    let framingStarted = false;
    const stopFramingIds = [];
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, {
            success: true,
            result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 },
          });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          const jobs = framingStarted
            ? [{ job_id: "framing-new-1", target: "127.0.0.1:23", state: stopFramingIds.length ? "unknown" : "running" }]
            : [];
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/device/framing") {
          framingStarted = true;
          // 模拟连接直接断开导致客户端 fetch 抛错，后端作业仍在跑
          req.socket.destroy();
          return;
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>" });
          }
          if (json.action === "stop_framing") {
            stopFramingIds.push(json.job_id);
            return reply(200, { success: true, result: "已停止走边框" });
          }
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const outDir = join(tempRoot, "out-m3a");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_framing", "dryrun_jog_and_return_origin"],
        cleanupTimeoutMs: 300,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.deepEqual(
        stopFramingIds,
        ["framing-new-1"],
        `走边框断线后不得在 .catch() 删登记，清理必须按差集+目标识别 framing-new-1 并发 stop_framing，实际：${JSON.stringify(stopFramingIds)}`,
      );
      const md = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(md.includes("机器可能仍在运动，请人工确认"), md);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  // M3b: 出现两个新增 framing 作业或目标不匹配（他人机器的 framing）时，归属不明，绝不误停他人作业，且报告醒目提示人工确认
  {
    let framingSent = false;
    const touchedIds = [];
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, {
            success: true,
            result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 },
          });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          const jobs = framingSent
            ? [{ job_id: "framing-other-machine", target: "192.168.1.99:23", state: "running" }]
            : [];
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/device/framing") {
          framingSent = true;
          req.socket.destroy();
          return;
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>" });
          }
          touchedIds.push({ action: json.action, job_id: json.job_id });
          return reply(200, { success: true, result: "ok" });
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const outDir = join(tempRoot, "out-m3b");
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir,
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_framing", "dryrun_jog_and_return_origin"],
        cleanupTimeoutMs: 250,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.deepEqual(
        touchedIds,
        [],
        `目标不匹配的他人走边框绝不能被 pause/resume/stop_framing，实际：${JSON.stringify(touchedIds)}`,
      );
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false);
      const md = readFileSync(join(outDir, "report.md"), "utf8");
      assert.ok(md.includes("机器可能仍在运动，请人工确认"), md);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  rmSync(tempRoot, { recursive: true, force: true });
});

test("M4: 中断信号触发后立即在统一请求层锁死所有运动/续雕请求，取消后续雕前中断绝不发 resume", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m4-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const abortCtrl = new AbortController();
  let wfId = null;
  let wfStatus = "preview_ready";
  let inStopTargets = false;
  let resumeHits = 0;
  let statusPollsAfterCancel = 0;

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, {
          success: true,
          result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 },
        });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        const jobs = inStopTargets ? [{ job_id: wfId, target: "127.0.0.1:23", state: wfStatus === "sending" ? "running" : "unknown" }] : [];
        return reply(200, { success: true, result: { jobs } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
      }
      if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
        wfId = "wf-m4-cancel-before-resume";
        wfStatus = "preview_ready";
        return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
      }
      if (req.method === "POST" && url.pathname === "/api/workflow") {
        if (json.action === "confirm_send") {
          wfStatus = "sending";
          inStopTargets = true;
          return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
        }
        if (json.action === "cancel") {
          wfStatus = "cancelled";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "cancelled" } });
        }
        if (json.action === "resume") {
          resumeHits += 1;
          return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
        }
        if (json.action === "status") {
          if (wfStatus === "sending") {
            return reply(200, {
              success: true,
              result: { workflow_id: wfId, status: "sending", send_result: { lines_sent: 6, total_lines: 20 } },
            });
          }
          statusPollsAfterCancel += 1;
          // 在取消确认可续雕返回的那一刻触发中断信号，验证绝不会继续发出 resume
          if (statusPollsAfterCancel === 1 && !abortCtrl.signal.aborted) {
            abortCtrl.abort("SIGINT");
          }
          return reply(200, {
            success: true,
            result: {
              workflow_id: wfId,
              status: "cancelled",
              send_result: { lines_sent: 6, total_lines: 20, can_resume: true, resumable_from_line: 3 },
            },
          });
        }
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action" && json.action === "status") {
        return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>" });
      }
      return reply(404, { success: false });
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  try {
    const outDir = join(tempRoot, "out-m4");
    const res = await runDryRunBench({
      url: `http://127.0.0.1:${server.address().port}`,
      runtimeDir,
      outDir,
      host: "127.0.0.1",
      telnetPort: 23,
      scenarios: ["dryrun_cancel_and_resume", "dryrun_jog_and_return_origin"],
      abortSignal: abortCtrl.signal,
      cleanupTimeoutMs: 250,
      log: () => {},
    });
    assert.notEqual(res.exitCode, 0);
    assert.equal(resumeHits, 0, "收到中断信号后统一请求层必须立刻锁死运动，绝不得发出 resume");
  } finally {
    server.closeAllConnections?.();
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("M5: 空 FS:/缺功率或速度样本绝不判通过，严格区分有效功率样本数与速度样本数", async () => {
  // 1) parseStatusReportText 拒绝空字段变 0（Number("") === 0 漏洞）
  const emptyFs = parseStatusReportText("<Idle|MPos:0,0,0|FS:,>");
  assert.equal(emptyFs?.fs, null, `FS:, 绝不能解析出 0：${JSON.stringify(emptyFs)}`);
  const missingSpindle = parseStatusReportText("<Run|MPos:1,2,0|FS:800,>");
  assert.equal(missingSpindle?.fs, null, `FS:800, 缺功率绝不能补成 0：${JSON.stringify(missingSpindle)}`);
  const feedOnly = parseStatusReportText("<Run|MPos:1,2,0|F:800|Ov:100,100,100>");
  assert.equal(feedOnly?.feed, 800);
  assert.equal(feedOnly?.spindle, null);
  assert.equal(feedOnly?.fs, null);

  // 2) 全程无 FS:/F: -> 功率与速度检查均必须失败（不得 pass）
  const noFsChecks = checkDryRunStatusReports({
    reports: ["<Idle|MPos:0,0,0|Ov:100,100,100>"],
    maxFeedMmMin: 2000,
    requireFinalIdle: false,
  });
  assert.equal(noFsChecks.find((c) => c.id === "dryrun_laser_power_zero")?.status, "fail");
  assert.equal(noFsChecks.find((c) => c.id === "dryrun_feed_within_limit")?.status, "fail");

  // 3) 仅有 F: 速度样本、无功率样本 -> 速度通过，但功率样本数为 0 必须判失败
  const feedOnlyChecks = checkDryRunStatusReports({
    reports: ["<Run|MPos:1,0,0|F:800>", "<Idle|MPos:0,0,0|F:0>"],
    maxFeedMmMin: 2000,
    requireFinalIdle: false,
  });
  assert.equal(feedOnlyChecks.find((c) => c.id === "dryrun_feed_within_limit")?.status, "pass");
  assert.equal(feedOnlyChecks.find((c) => c.id === "dryrun_laser_power_zero")?.status, "fail");

  // 4) 端到端 L2：状态报告不含 FS: 时整次不得退出 0
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m5-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, { success: true, result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 } });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        return reply(200, { success: true, result: { jobs: [] } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        if (json.action === "status") {
          return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0.000,0.000,0.000|Ov:100,100,100>" });
        }
        return reply(200, { success: true, result: "ok" });
      }
      return reply(404, { success: false });
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  try {
    const res = await runDryRunBench({
      url: `http://127.0.0.1:${server.address().port}`,
      runtimeDir,
      outDir: join(tempRoot, "out-m5"),
      host: "127.0.0.1",
      telnetPort: 23,
      scenarios: ["dryrun_jog_and_return_origin"],
      log: () => {},
    });
    assert.notEqual(res.exitCode, 0, "无功率/速度样本时整次绝不得判通过");
    assert.equal(res.summary.powerSampleCount, 0);
    assert.equal(res.summary.feedSampleCount, 0);
  } finally {
    server.closeAllConnections?.();
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("M6: 最终状态查询失败、解析失败或早于最后一次动作时绝不能用历史 Idle 充数通过", async () => {
  const histReports = ["<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>"];
  const lastActionAtMs = 1_700_000_005_000;
  const idleParsed = parseStatusReportText("<Idle|MPos:0,0,0|FS:0,0>");
  for (const [label, finalStatus] of [
    ["http_failed", { httpOk: false, apiSuccess: false, raw: "", parsed: null, queriedAtMs: lastActionAtMs + 50, error: "HTTP 500" }],
    ["api_failed", { httpOk: true, apiSuccess: false, raw: "<Idle|MPos:0,0,0|FS:0,0>", parsed: idleParsed, queriedAtMs: lastActionAtMs + 50 }],
    ["parse_failed", { httpOk: true, apiSuccess: true, raw: "garbage", parsed: null, queriedAtMs: lastActionAtMs + 50 }],
    ["stale_timestamp", { httpOk: true, apiSuccess: true, raw: "<Idle|MPos:0,0,0|FS:0,0>", parsed: idleParsed, queriedAtMs: lastActionAtMs - 10 }],
  ]) {
    const checks = checkDryRunStatusReports({
      reports: histReports,
      maxFeedMmMin: 2000,
      requireFinalIdle: true,
      finalStatus,
      lastActionAtMs,
    });
    assert.equal(
      checks.find((c) => c.id === "dryrun_idle_after_finish")?.status,
      "fail",
      `${label} 绝不能借历史 Idle 通过：${JSON.stringify(checks)}`,
    );
  }

  // 端到端 L2：前面状态查询全是 Idle，但最后一次 final 状态查询失败（HTTP 500）-> 整次必须失败
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m6-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  let statusCalls = 0;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    let body = "";
    req.on("data", (c) => { body += c; });
    req.on("end", () => {
      const json = body ? JSON.parse(body) : {};
      const reply = (code, payload) => {
        res.writeHead(code, { "Content-Type": "application/json" });
        res.end(JSON.stringify(payload));
      };
      if (req.method === "GET" && url.pathname === "/api/system/info") {
        return reply(200, { success: true, result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 } });
      }
      if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
        return reply(200, { success: true, result: { jobs: [] } });
      }
      if (req.method === "POST" && url.pathname === "/api/connection/check") {
        return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
      }
      if (req.method === "POST" && url.pathname === "/api/safe-action") {
        if (json.action === "status") {
          statusCalls += 1;
          // 第 1 次 precheck，第 2 次 relative_move 后，第 3 次 absolute_move 后，第 4 次 final 故意返回 500
          if (statusCalls >= 4) {
            return reply(500, { success: false, result: "设备超时无响应" });
          }
          return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>" });
        }
        return reply(200, { success: true, result: "ok" });
      }
      return reply(404, { success: false });
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  try {
    const res = await runDryRunBench({
      url: `http://127.0.0.1:${server.address().port}`,
      runtimeDir,
      outDir: join(tempRoot, "out-m6"),
      host: "127.0.0.1",
      telnetPort: 23,
      scenarios: ["dryrun_jog_and_return_origin"],
      log: () => {},
    });
    assert.notEqual(res.exitCode, 0, "final 状态查询失败时绝不得用历史 Idle 判通过");
    assert.equal(res.checks.find((c) => c.id === "dryrun_idle_after_finish")?.status, "fail");
  } finally {
    server.closeAllConnections?.();
    await new Promise((r) => server.close(r));
    rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("M7: pollWorkflow 超时显式失败、断点不可用按没测（不判通过）、4 次倍率逐项校验成功", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-m7-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });

  // M7a: 断点不可用（任务在取消生效前已完成，未执行续雕）-> 按 not_tested 处理，绝不判通过，单测该场景时 exitCode !== 0
  {
    let wfId = null;
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, { success: true, result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 } });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          return reply(200, { success: true, result: { jobs: [] } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          wfId = "wf-m7-no-resume";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
          if (json.action === "cancel") return reply(200, { success: true, result: { workflow_id: wfId, status: "completed" } });
          if (json.action === "status") {
            return reply(200, {
              success: true,
              result: {
                workflow_id: wfId,
                status: "completed",
                send_result: { success: true, running: false, phase: "completed", can_resume: false, lines_sent: 10, total_lines: 10 },
              },
            });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action" && json.action === "status") {
          return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>" });
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir: join(tempRoot, "out-m7a"),
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_cancel_and_resume"],
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0, "未执行续雕时绝不能退出 0");
      assert.equal(res.summary.scenarios[0].status, "not_tested", JSON.stringify(res.summary.scenarios[0]));
      assert.equal(res.summary.passedScenarios, 0);
      assert.equal(res.summary.notTestedScenarios, 1);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  // M7b: 4 次实时倍率中有 2 次失败（no_active_job）-> 绝不能算通过
  {
    let wfId = null;
    let idleChecked = false;
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, { success: true, result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 } });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          return reply(200, { success: true, result: { jobs: [] } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          wfId = "wf-m7-partial-ov";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
          if (json.action === "status") {
            return reply(200, { success: true, result: { workflow_id: wfId, status: "completed", send_result: { success: true, running: false, phase: "completed", lines_sent: 10, total_lines: 10 } } });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action") {
          if (json.action === "status") {
            return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>" });
          }
          if (json.action === "feed_override_plus_10" && !idleChecked) {
            idleChecked = true;
            return reply(400, { success: false, result: "idle", detail: "no_active_job" });
          }
          if (json.action === "feed_override_plus_10" || json.action === "feed_override_reset") {
            return reply(200, { success: true, result: "ok" });
          }
          // 后两次倍率失败
          return reply(400, { success: false, result: "当前没有运行中任务", detail: "no_active_job" });
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir: join(tempRoot, "out-m7b"),
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_live_override"],
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0, "4 次倍率未全部成功绝不得判通过");
      assert.equal(res.summary.scenarios[0].status, "failed", JSON.stringify(res.summary.scenarios[0]));
      assert.equal(res.summary.passedScenarios, 0);
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  // M7c: pollWorkflow 超时必须显式报错失败（且尝试清理在途作业）
  {
    let wfId = null;
    let cancelSeen = false;
    const server = http.createServer((req, res) => {
      const url = new URL(req.url || "/", "http://127.0.0.1");
      let body = "";
      req.on("data", (c) => { body += c; });
      req.on("end", () => {
        const json = body ? JSON.parse(body) : {};
        const reply = (code, payload) => {
          res.writeHead(code, { "Content-Type": "application/json" });
          res.end(JSON.stringify(payload));
        };
        if (req.method === "GET" && url.pathname === "/api/system/info") {
          return reply(200, { success: true, result: { laser_dry_run_enabled: true, laser_bench_dry_run_enforced: true, dry_run_max_feed_mm_min: 2000, laser_dry_run_effective_max_feed_mm_min: 1000 } });
        }
        if (req.method === "GET" && url.pathname === "/api/jobs/stop-targets") {
          const jobs = wfId ? [{ job_id: wfId, target: "127.0.0.1:23", state: cancelSeen ? "unknown" : "running" }] : [];
          return reply(200, { success: true, result: { jobs } });
        }
        if (req.method === "POST" && url.pathname === "/api/connection/check") {
          return reply(200, { success: true, result: { connected: true, homing_enabled: true, machine_limits: { x_travel_mm: 300, y_travel_mm: 200 }, summary: "ok" } });
        }
        if (req.method === "POST" && url.pathname === "/api/text-task/generate") {
          wfId = "wf-m7-timeout";
          return reply(200, { success: true, result: { workflow_id: wfId, status: "preview_ready" } });
        }
        if (req.method === "POST" && url.pathname === "/api/workflow") {
          if (json.action === "confirm_send") return reply(200, { success: true, result: { workflow_id: wfId, status: "sending" } });
          if (json.action === "cancel") {
            cancelSeen = true;
            return reply(200, { success: true, result: { workflow_id: wfId, status: "cancelled" } });
          }
          if (json.action === "status") {
            return reply(200, { success: true, result: { workflow_id: wfId, status: cancelSeen ? "cancelled" : "sending", send_result: { lines_sent: 1, total_lines: 10 } } });
          }
        }
        if (req.method === "POST" && url.pathname === "/api/safe-action" && json.action === "status") {
          return reply(200, { success: true, result: "Idle", detail: "<Idle|MPos:0.000,0.000,0.000|FS:0,0|Ov:100,100,100>" });
        }
        return reply(404, { success: false });
      });
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    try {
      const res = await runDryRunBench({
        url: `http://127.0.0.1:${server.address().port}`,
        runtimeDir,
        outDir: join(tempRoot, "out-m7c"),
        host: "127.0.0.1",
        telnetPort: 23,
        scenarios: ["dryrun_text_small"],
        pollTimeoutMs: 180,
        cleanupTimeoutMs: 200,
        log: () => {},
      });
      assert.notEqual(res.exitCode, 0);
      assert.equal(res.summary.scenarios[0].status, "failed");
      assert.ok(
        res.scenarioResults[0].failures.some((f) => /timeout|超时/i.test(`${f.id} ${f.title} ${f.message}`)),
        `pollWorkflow 超时必须显式记为超时失败：${JSON.stringify(res.scenarioResults[0].failures)}`,
      );
      assert.equal(cancelSeen, true, "超时后仍在运行的作业必须触发清理 cancel");
    } finally {
      server.closeAllConnections?.();
      await new Promise((r) => server.close(r));
    }
  }

  rmSync(tempRoot, { recursive: true, force: true });
});

// ---------------------------------------------------------------------------
// 5. 隔离真实 moss-host + 回环模拟机（sim-grbl）实跑完整 L2 与三类中断/断连验证
//    （声明：全程为回环模拟机结果，不等同于真机实测）
// ---------------------------------------------------------------------------

const DRYRUN_BENCH_SCRIPT = resolve(fileURLToPath(new URL("../laser-bench/laser-dryrun-bench.mjs", import.meta.url)));

function isMotionGcodeLine(rawLine) {
  const s = String(rawLine || "").trim();
  if (!s || s.startsWith(";") || s.startsWith("(")) return false;
  if (/^\$H\b/i.test(s) || /^\$J=/i.test(s)) return true;
  if (/^\$/.test(s)) return false;
  const clean = s.split(";")[0].replace(/\([^)]*\)/g, "").trim();
  if (!clean) return false;
  if (/\bG92\b/i.test(clean)) return false;
  if (/^(?:N\d+\s+)?(?:M5(?:\s+S0)?|G4\s*P0(?:\.0*)?|G21|G90|G91|G94)$/i.test(clean)) return false;
  return /\bG0?[0-3]\b|\b[XYZ][+-]?\d/i.test(clean);
}

async function setupIsolatedDryRunHost({ ackDelayMs = 8, profile = "fluidnc", faults = {}, maxFeedMmMin = 2000 } = {}) {
  const tempRoot = mkdtempSync(join(tmpdir(), "moss-l2-real-host-"));
  const runtimeDir = join(tempRoot, "runtime");
  mkdirSync(runtimeDir, { recursive: true });
  const sim = await startGrblSimulator({ profile, ackDelayMs, faults });
  let host = null;
  try {
    host = await startIsolatedHost({
      exePath: detectedHostBin,
      runtimeDir,
      enableProcessTrace: false,
    });
    const connBody = {
      connection_mode: "network",
      network_host: "127.0.0.1",
      network_telnet_port: sim.port,
    };
    const checkRes = await fetch(`${host.baseUrl}/api/connection/check`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(connBody),
    });
    const checkJson = await checkRes.json();
    assert.equal(checkRes.ok && checkJson?.result?.connected === true, true, `隔离 moss-host 握手模拟机失败：${JSON.stringify(checkJson)}`);

    const setRes = await fetch(`${host.baseUrl}/api/settings`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ laser_dry_run_enabled: true, dry_run_max_feed_mm_min: maxFeedMmMin }),
    });
    const setJson = await setRes.json();
    assert.equal(setRes.ok && setJson?.success === true, true, `开启空跑失败：${JSON.stringify(setJson)}`);

    const infoRes = await fetch(`${host.baseUrl}/api/system/info`);
    const infoJson = await infoRes.json();
    assert.equal(infoJson?.result?.laser_bench_dry_run_enforced, true, "真实后端必须返回 laser_bench_dry_run_enforced=true");
    assert.equal(infoJson?.result?.laser_dry_run_enabled, true);

    return {
      tempRoot,
      runtimeDir,
      sim,
      host,
      connOpts: { connectionMode: "network", host: "127.0.0.1", telnetPort: sim.port },
      async close() {
        await host?.stop().catch(() => null);
        await sim.close().catch(() => null);
        rmSync(tempRoot, { recursive: true, force: true });
      },
    };
  } catch (err) {
    await host?.stop().catch(() => null);
    await sim.close().catch(() => null);
    rmSync(tempRoot, { recursive: true, force: true });
    throw err;
  }
}

function readStepsJsonl(outDir) {
  const file = join(outDir, "steps.jsonl");
  if (!existsSync(file)) return [];
  return readFileSync(file, "utf8")
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

async function waitForCondition(predicate, timeoutMs = 15_000, intervalMs = 20) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = predicate();
    if (val) return val;
    await new Promise((r) => setTimeout(r, intervalMs));
  }
  return null;
}

function waitForChildExit(child, timeoutMs = 15_000) {
  return new Promise((resolvePromise, rejectPromise) => {
    const timer = setTimeout(() => {
      try { child.kill("SIGKILL"); } catch {}
      rejectPromise(new Error(`子进程未在 ${timeoutMs}ms 内退出`));
    }, timeoutMs);
    child.once("exit", (code, signal) => {
      clearTimeout(timer);
      resolvePromise({ code, signal });
    });
    child.once("error", (err) => {
      clearTimeout(timer);
      rejectPromise(err);
    });
  });
}

test(
  "真实隔离 moss-host + sim-grbl：完整 L2 空跑全部 6 场景通过、零出光且样本齐全（模拟机）",
  { skip: !detectedHostBin && "未构建 moss-host 二进制" },
  async () => {
    // 使用 25ms ACK 模拟物理运动窗口，使走边框暂停/继续、取消续雕与运行中 4 次倍率均稳定落在运行期内
    const env = await setupIsolatedDryRunHost({ ackDelayMs: 25, profile: "fluidnc", maxFeedMmMin: 2000 });
    try {
      const outDir = join(env.tempRoot, "out-full-l2");
      const res = await runDryRunBench({
        url: env.host.baseUrl,
        runtimeDir: env.runtimeDir,
        outDir,
        ...env.connOpts,
        installSignalHandlers: false,
        log: () => {},
      });
      assert.equal(
        res.exitCode,
        0,
        `完整 L2 应退出 0，实际 ${res.exitCode}；scenarioResults=${JSON.stringify(res.scenarioResults)}；checks=${JSON.stringify(res.checks)}`,
      );
      assert.equal(res.summary.passedScenarios, 6, `全部 6 场景应通过：${JSON.stringify(res.summary.scenarios)}`);
      assert.equal(res.summary.failedScenarios, 0);
      assert.equal(res.summary.notTestedScenarios, 0);
      assert.equal(res.summary.safetyViolationCount, 0);
      assert.equal(res.summary.errorViolationCount, 0);
      assert.ok(res.summary.powerSampleCount > 0, `必须有有效功率样本：${res.summary.powerSampleCount}`);
      assert.ok(res.summary.feedSampleCount > 0, `必须有有效速度样本：${res.summary.feedSampleCount}`);
      const scById = Object.fromEntries(res.summary.scenarios.map((s) => [s.id, s]));
      assert.match(scById.dryrun_framing.note, /已验证暂停\/继续并完成/, `走边框场景须真实验证暂停与继续：${JSON.stringify(scById.dryrun_framing)}`);
      assert.match(scById.dryrun_cancel_and_resume.note, /已从第 \d+ 行续雕完成/, `续雕场景必须真实执行续雕：${JSON.stringify(scById.dryrun_cancel_and_resume)}`);
      assert.match(scById.dryrun_live_override.note, /运行中倍率命中 4\/4/, `倍率场景必须 4/4 命中：${JSON.stringify(scById.dryrun_live_override)}`);

      // 核对模拟机线缆层：全程零 S>0 出光段，所有切削速度不超空跑上限
      const snap = env.sim.snapshot();
      const litSegments = snap.segments.filter((s) => s.laserOn || s.sValue > 0);
      assert.equal(litSegments.length, 0, `空跑模式模拟机绝不能出现 S>0 或出光段：${JSON.stringify(litSegments.slice(0, 3))}`);
      const overFeed = snap.segments.filter((s) => s.motionMode !== "G0" && s.feedRate > 2005);
      assert.equal(overFeed.length, 0, `空跑模式模拟机速度不得超限：${JSON.stringify(overFeed.slice(0, 3))}`);
      // 核对模拟机收到全部 4 项实时倍率字节（0x91/0x90/0x9B/0x99）
      const rtBytes = new Set(snap.events.filter((e) => e.type === "realtime").map((e) => e.byte));
      for (const expectedByte of [0x91, 0x90, 0x9b, 0x99]) {
        assert.ok(rtBytes.has(expectedByte), `模拟机应收到实时倍率字节 0x${expectedByte.toString(16)}`);
      }
    } finally {
      await env.close();
    }
  },
);

test(
  "真实隔离 moss-host + sim-grbl：走边框途中 Ctrl+C（SIGINT）——中止后模拟机零运动指令且报告醒目提示人工确认（模拟机）",
  { skip: !detectedHostBin && "未构建 moss-host 二进制" },
  async () => {
    const env = await setupIsolatedDryRunHost({ ackDelayMs: 60, profile: "fluidnc", maxFeedMmMin: 2000 });
    try {
      const outDir = join(env.tempRoot, "out-sigint-framing");
      const child = spawn(
        process.execPath,
        [
          DRYRUN_BENCH_SCRIPT,
          "--url", env.host.baseUrl,
          "--runtime-dir", env.runtimeDir,
          "--out-dir", outDir,
          "--mode", "network",
          "--host", "127.0.0.1",
          "--telnet-port", String(env.sim.port),
          "--scenario", "dryrun_framing,dryrun_jog_and_return_origin",
        ],
        { stdio: ["ignore", "pipe", "pipe"] },
      );
      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (d) => { stdout += String(d); });
      child.stderr.on("data", (d) => { stderr += String(d); });
      const exitPromise = waitForChildExit(child, 15_000);

      // 等走边框已向模拟机发出首条运动指令，再发真实 Ctrl+C (SIGINT)
      const firstMotion = await waitForCondition(
        () => env.sim.lines.find((l) => isMotionGcodeLine(l.line)),
        15_000,
        15,
      );
      assert.ok(firstMotion, `未等到走边框运动指令；stdout=${stdout} stderr=${stderr}`);
      const sigintAtMs = Date.now();
      child.kill("SIGINT");

      const exit = await exitPromise;
      assert.notEqual(exit.code, 0, `SIGINT 中止必须非 0 退出：${JSON.stringify(exit)}`);

      // 核对归档与醒目告警
      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      const summary = JSON.parse(readFileSync(join(outDir, "summary.json"), "utf8"));
      const steps = readStepsJsonl(outDir);
      assert.equal(summary.interruptedSignal, "SIGINT");
      assert.equal(summary.cleanup?.triggered, true, `必须触发走边框清理：${JSON.stringify(summary.cleanup)}`);
      assert.equal(summary.cleanup?.allConfirmedStopped, false, `真实后端 stop_framing 进待确认列表，不得判为已停稳：${JSON.stringify(summary.cleanup)}`);
      assert.ok(
        steps.some((s) => s.route === "/api/safe-action" && s.request?.action === "stop_framing"),
        `走边框中断清理必须调用 stop_framing：${JSON.stringify(steps.filter((s) => s.scenario === "abort_cleanup"))}`,
      );
      assert.match(reportMd, /机器可能仍在运动，请人工确认/, `报告首部必须醒目标注人工确认：${reportMd.slice(0, 600)}`);

      // HTTP 层：SIGINT 之后零运动请求（后续 dryrun_jog_and_return_origin 未启动）
      const motionStepsAfterSigint = steps.filter(
        (s) => s.tsMs >= sigintAtMs && isMotionOrControlRequest(s.method, s.route, s.request),
      );
      assert.equal(motionStepsAfterSigint.length, 0, `SIGINT 后绝不能再发运动 HTTP 请求：${JSON.stringify(motionStepsAfterSigint)}`);
      assert.equal(
        steps.some((s) => s.scenario === "dryrun_jog_and_return_origin"),
        false,
        "后续点动场景绝不能启动",
      );

      // 模拟机线缆层：收到 0x18 停止字节，且停机字节之后模拟机收到 0 条运动指令、0 次恢复(~)与 0 次倍率字节
      const snap = env.sim.snapshot();
      const resetAfterSigint = snap.events.find((e) => e.type === "realtime" && e.byte === 0x18 && e.tsMs >= sigintAtMs - 100);
      assert.ok(resetAfterSigint, `走边框清理须向模拟机发出 0x18 急停/停机：${JSON.stringify(snap.events.filter((e) => e.type === "realtime"))}`);
      const resetIdx = snap.events.indexOf(resetAfterSigint);
      const wireAfterStop = snap.events.slice(resetIdx + 1);
      const motionLinesAfterStop = wireAfterStop.filter((e) => e.type === "line" && isMotionGcodeLine(e.line));
      const resumeOrOverrideAfterStop = wireAfterStop.filter(
        (e) => e.type === "realtime" && (e.byte === 0x7e || isOverrideRealtimeByte(e.byte)),
      );
      assert.equal(motionLinesAfterStop.length, 0, `停机后模拟机收到多余运动指令：${JSON.stringify(motionLinesAfterStop)}`);
      assert.equal(resumeOrOverrideAfterStop.length, 0, `停机后模拟机收到恢复或倍率字节：${JSON.stringify(resumeOrOverrideAfterStop)}`);
    } finally {
      await env.close();
    }
  },
);

test(
  "真实隔离 moss-host + sim-grbl：取消后续雕前 Ctrl+C（SIGINT）——绝不发 resume、模拟机零后续运动指令且报告醒目提示（模拟机）",
  { skip: !detectedHostBin && "未构建 moss-host 二进制" },
  async () => {
    const env = await setupIsolatedDryRunHost({ ackDelayMs: 15, profile: "fluidnc", maxFeedMmMin: 2000 });
    try {
      const outDir = join(env.tempRoot, "out-sigint-before-resume");
      const child = spawn(
        process.execPath,
        [
          DRYRUN_BENCH_SCRIPT,
          "--url", env.host.baseUrl,
          "--runtime-dir", env.runtimeDir,
          "--out-dir", outDir,
          "--mode", "network",
          "--host", "127.0.0.1",
          "--telnet-port", String(env.sim.port),
          "--scenario", "dryrun_cancel_and_resume,dryrun_jog_and_return_origin",
        ],
        { stdio: ["ignore", "pipe", "pipe"] },
      );
      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (d) => { stdout += String(d); });
      child.stderr.on("data", (d) => { stderr += String(d); });
      const exitPromise = waitForChildExit(child, 15_000);

      // 等取消动作向模拟机发出 0x21 (FeedHold) 或 0x18 (SoftReset)，立即在续雕前送出 SIGINT
      const cancelResetEvent = await waitForCondition(
        () => env.sim.events.find((e) => e.type === "realtime" && (e.byte === 0x21 || e.byte === 0x18)),
        15_000,
        10,
      );
      assert.ok(cancelResetEvent, `未等到取消阶段的实时停机字节；stdout=${stdout} stderr=${stderr}`);
      const sigintAtMs = Date.now();
      child.kill("SIGINT");

      const exit = await exitPromise;
      assert.notEqual(exit.code, 0, `SIGINT 中止必须非 0 退出：${JSON.stringify(exit)}`);

      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      const summary = JSON.parse(readFileSync(join(outDir, "summary.json"), "utf8"));
      const steps = readStepsJsonl(outDir);

      // 绝不发出 resume，也绝不启动后续点动场景
      const resumeSteps = steps.filter((s) => s.route === "/api/workflow" && s.request?.action === "resume");
      assert.equal(resumeSteps.length, 0, `SIGINT 后绝不能发出 resume：${JSON.stringify(resumeSteps)}`);
      assert.equal(steps.some((s) => s.scenario === "dryrun_jog_and_return_origin"), false);
      assert.equal(summary.interruptedSignal, "SIGINT");
      assert.equal(summary.cleanup?.triggered, true);
      assert.equal(summary.cleanup?.allConfirmedStopped, false, `取消作业在 stop-targets 中为 unknown，不得判停稳：${JSON.stringify(summary.cleanup)}`);
      assert.match(reportMd, /机器可能仍在运动，请人工确认/, `报告须醒目提示人工确认：${reportMd.slice(0, 600)}`);

      // 模拟机线缆层：取消软复位 0x18 之后，模拟机收到 0 条运动指令
      const snap = env.sim.snapshot();
      const lastReset = [...snap.events].reverse().find((e) => e.type === "realtime" && e.byte === 0x18);
      assert.ok(lastReset, `取消流程应向模拟机发出 0x18：${JSON.stringify(snap.events.filter((e) => e.type === "realtime"))}`);
      const wireAfterCancelReset = snap.events.slice(snap.events.indexOf(lastReset) + 1);
      const motionLinesAfterCancel = wireAfterCancelReset.filter((e) => e.type === "line" && isMotionGcodeLine(e.line));
      assert.equal(motionLinesAfterCancel.length, 0, `取消+SIGINT 后模拟机绝不得再收到运动指令：${JSON.stringify(motionLinesAfterCancel)}`);
      assert.ok(sigintAtMs > 0);
    } finally {
      await env.close();
    }
  },
);

test(
  "真实隔离 moss-host + sim-grbl：作业运行中断开模拟机——锁死后续场景、模拟机零后续运动指令且报告醒目提示（模拟机）",
  { skip: !detectedHostBin && "未构建 moss-host 二进制" },
  async () => {
    const env = await setupIsolatedDryRunHost({ ackDelayMs: 15, profile: "fluidnc", maxFeedMmMin: 2000 });
    try {
      // 握手与开空跑完成后，再注入「执行第 6 行 G-code 时强制断开 TCP 连接」故障
      env.sim.setFaults({ disconnectAfterLines: 6 });

      const outDir = join(env.tempRoot, "out-sim-disconnect");
      const res = await runDryRunBench({
        url: env.host.baseUrl,
        runtimeDir: env.runtimeDir,
        outDir,
        ...env.connOpts,
        scenarios: ["dryrun_text_small", "dryrun_jog_and_return_origin"],
        installSignalHandlers: false,
        log: () => {},
      });

      assert.notEqual(res.exitCode, 0, "模拟机中途断开必须非 0 退出");
      assert.equal(res.summary.scenarios.length, 1, `前序作业停机未确认后不得运行后续场景：${JSON.stringify(res.summary.scenarios)}`);
      assert.equal(res.summary.scenarios[0].id, "dryrun_text_small");
      assert.equal(res.summary.scenarios[0].status, "failed");
      assert.equal(res.summary.cleanup?.triggered, true);
      assert.equal(res.summary.cleanup?.allConfirmedStopped, false, `断连作业在 stop-targets 为 unknown，不得判停稳：${JSON.stringify(res.summary.cleanup)}`);
      assert.ok(res.summary.motionLockReason, "断连后必须锁死后续运动请求");

      const reportMd = readFileSync(join(outDir, "report.md"), "utf8");
      assert.match(reportMd, /机器可能仍在运动，请人工确认/, `报告首部必须醒目标注人工确认：${reportMd.slice(0, 600)}`);

      const steps = readStepsJsonl(outDir);
      assert.equal(
        steps.some((s) => s.scenario === "dryrun_jog_and_return_origin"),
        false,
        "后续点动场景绝不能发起任何请求",
      );

      // 模拟机线缆层：注入 disconnect 故障并断开连接之后，模拟机绝不再收到任何运动指令（含新连接）
      const snap = env.sim.snapshot();
      const faultEvent = snap.events.find((e) => e.type === "fault" && e.fault === "disconnect");
      assert.ok(faultEvent, "应实际触发模拟机中途断开故障");
      const disconnectEvent = snap.events.find((e) => e.type === "disconnect" && e.connId === faultEvent.connId);
      assert.ok(disconnectEvent, "应记录原连接断开事件");
      const wireAfterDisconnect = snap.events.slice(snap.events.indexOf(disconnectEvent) + 1);
      const motionLinesAfterDisconnect = wireAfterDisconnect.filter((e) => e.type === "line" && isMotionGcodeLine(e.line));
      const newConnMotion = snap.events.filter((e) => e.connId > faultEvent.connId && e.type === "line" && isMotionGcodeLine(e.line));
      assert.equal(
        motionLinesAfterDisconnect.length,
        0,
        `模拟机中途断开后绝不得再收到运动指令：${JSON.stringify(motionLinesAfterDisconnect)}`,
      );
      assert.equal(
        newConnMotion.length,
        0,
        `模拟机中途断开后绝不得重连下发新运动指令：${JSON.stringify(newConnMotion)}`,
      );
    } finally {
      await env.close();
    }
  },
);
