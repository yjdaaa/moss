import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync, utimesSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test, { describe } from "node:test";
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

test("模拟器在空跑中断测试中保持 Hold 并继续回入队 ACK，直到复位", async () => {
  const sim = await startGrblSimulator({ profile: "fluidnc", ackDelayMs: 30, faults: { motionAfterAckMs: 6000 } });
  let client;
  try {
    client = await connectTcp(sim.port);
    client.socket.write("G1 X1 F600 S0\nG1 X2 F600 S0\n!?");
    assert.match(await client.readLine(), /^<Hold:0\|/);
    assert.equal(await client.readLine(), "ok");
    assert.equal(await client.readLine(), "ok");
    const order = sim.events.filter((e) => e.type === "line" || e.byte === 0x21 || e.type === "motion_ack");
    assert.deepEqual(order.map((e) => e.type), ["line", "line", "realtime", "motion_ack", "motion_ack"]);
    assert.equal(sim.snapshot().machine.state, "Hold:0");
    client.socket.write(Buffer.from([0x18]));
    await client.readUntil((line) => line.includes("FluidNC"));
    assert.equal(sim.snapshot().machine.state, "Idle");
  } finally {
    client?.socket.destroy();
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
    finalStatus: { httpOk: true, apiSuccess: true, parsed: parseStatusReportText("<Idle|FS:0,0>"), raw: "<Idle|FS:0,0>" },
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

test("r140: laser-dryrun-bench 严格校验 CLI 参数，异常参数零请求", async () => {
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

});

test("M1: 新 L2 脚本连旧版 MOSS（缺 laser_bench_run_lease 或为 false）直接预检阻断，提示更新 MOSS，零运动请求", async () => {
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
            version: "0.6.0-old", laser_bench_dry_run_enforced: true,
            laser_connected: true,
            laser_dry_run_enabled: true,
            dry_run_max_feed_mm_min: 2000,
            laser_dry_run_effective_max_feed_mm_min: 1000,
          };
          if (capabilityField !== undefined) {
            result.laser_bench_run_lease = capabilityField;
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

  for (const state of ["Idle", "Hold:0", "Run"]) {
    const checks = checkDryRunStatusReports({ reports: [`<${state}|MPos:0,0,0|FS:0,0>`], requireFinalIdle: false });
    for (const id of ["dryrun_laser_power_zero", "dryrun_feed_within_limit"]) {
      assert.equal(checks.find((c) => c.id === id).status, "fail");
      assert.match(checks.find((c) => c.id === id).message, /未证实/);
    }
  }
});

test("M6: 最终状态查询失败、解析失败或早于最后一次动作时绝不能用历史 Idle 充数通过", async () => {
  const histReports = ["<Idle|MPos:0,0,0|FS:0,0|Ov:100,100,100>"];
  const lastActionAtMs = 1_700_000_005_000;
  const idleParsed = parseStatusReportText("<Idle|MPos:0,0,0|FS:0,0>");
  for (const [label, finalStatus] of [
    ["missing", undefined],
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

});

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
      envOverrides: { MOSS_DISABLE_MODEL_CATALOG_AUTO_SYNC: "true" },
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
    assert.equal(infoJson?.result?.laser_bench_run_lease, true, "真实后端必须返回 laser_bench_run_lease=true");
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

const isolatedOnly = { skip: !detectedHostBin && "未构建 moss-host 二进制" };
const aiCli = fileURLToPath(new URL("../ai-test.mjs", import.meta.url));
const warning = "可能仍在运动，请到机器旁确认，必要时按实体急停";

function launchBench(env, scenario, { port = env.host.port, direct = false } = {}) {
  const clientDir = join(env.tempRoot, "client");
  const archive = join(env.tempRoot, "simulated");
  const outDir = direct ? archive : join(archive, "child", "laser.dryrun");
  mkdirSync(clientDir, { recursive: true });
  writeFileSync(join(clientDir, "settings.json"), JSON.stringify({
    web_port: port,
    laser_verified_connection: { fields: { connection_mode: "network", network_host: env.sim.host, network_telnet_port: env.sim.port } },
  }));
  const args = direct ? [DRYRUN_BENCH_SCRIPT] : [aiCli, "run", "laser.dryrun"];
  args.push("--runtime-dir", clientDir, "--out-dir", archive);
  if (scenario) args.push("--scenario", scenario);
  // Windows 的 ChildProcess.kill("SIGINT") 会强杀父进程，测试改为触发同一 Node 信号处理器。
  const win = process.platform === "win32";
  if (win) {
    const inject = 'process.on("message", name => process.emit(name, name)); process.channel.unref();';
    args.unshift("--import", "data:text/javascript," + encodeURIComponent(inject));
  }
  const child = spawn(process.execPath, args, { stdio: win ? ["ignore", "pipe", "pipe", "ipc"] : ["ignore", "pipe", "pipe"] });
  const interrupt = () => win ? child.send("SIGINT") : child.kill("SIGINT");
  let output = "";
  child.stdout.on("data", (chunk) => { output += chunk; });
  child.stderr.on("data", (chunk) => { output += chunk; });
  const done = waitForChildExit(child, 60_000);
  return { child, done, archive, outDir, interrupt, output: () => output };
}

async function api(env, route, body, headers = {}) {
  const res = await fetch(env.host.baseUrl + route, {
    method: body ? "POST" : "GET",
    headers: { "Content-Type": "application/json", ...headers },
    body: JSON.stringify(body), signal: AbortSignal.timeout(5000),
  });
  const data = await res.json();
  assert.ok(res.ok && data.success, `${route} ${res.status} ${JSON.stringify(data)}`);
  return data.result;
}

// 只在隔离模拟机上扮演操作员，必须先看见本轮复位字节、机器 Idle 和后端待确认。
// 生产脚本没有调用现场确认接口的权限。
async function confirmSimulatedCheckpoint(env, run) {
  const deadline = Date.now() + 36_000;
  while (Date.now() < deadline && run.child.exitCode === null) {
    if (env.sim.events.some((e) => e.type === "realtime" && e.byte === 0x18)) {
      const { jobs } = await api(env, "/api/jobs/stop-targets");
      const job = jobs.find((j) => j.state === "unknown");
      if (job) {
        const snap = env.sim.snapshot();
        assert.equal(snap.machine.state, "Idle", "取消复位后仍未 Idle " + snap.events.filter((e) => e.type === "realtime").slice(-10).map((e) => e.hex));
        const ack = await api(env, "/api/jobs/acknowledge-stop", { job_id: job.job_id, confirmed: true });
        assert.equal(ack.acknowledged, true);
        return;
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 35));
  }
  assert.fail("未到达模拟停机确认阶段 " + run.output());
}

test("隔离模拟机完整 L2 经统一命令跑通 6 项，取消换新授权，核对实际字节", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 25 });
  const run = launchBench(env);
  try {
    await confirmSimulatedCheckpoint(env, run);
    const exit = await run.done;
    const summary = JSON.parse(readFileSync(join(run.outDir, "summary.json")));
    assert.equal(exit.code, 0, JSON.stringify(summary) + run.output());
    assert.equal(summary.passedScenarios, 6);
    assert.equal(summary.notTestedScenarios, 0);
    assert.equal(summary.safetyViolationCount, 0);
    assert.equal(summary.errorViolationCount, 0);
    assert.equal(summary.unconfirmedStop, false);
    assert.ok(summary.powerSampleCount > 0 && summary.feedSampleCount > 0);
    assert.equal(summary.runs.length, 2);
    assert.equal(summary.runs[0].reason, "checkpoint");
    assert.equal(summary.runs[1].actions[0].action, "resume");
    assert.ok(summary.runs.every((r) => !r.valid && r.stopped && r.actions.every((a) => a.stopped)));
    const steps = readStepsJsonl(run.outDir);
    assert.equal(steps.filter((s) => s.route === "/api/bench/run/start").length, 2);
    assert.equal(steps.some((s) => s.route === "/api/jobs/acknowledge-stop" || s.response?.result?.run_id), false);
    assert.ok(steps.some((s) => s.scenario === "final" && s.response?.detail?.startsWith("<Idle")));
    const snap = env.sim.snapshot();
    assert.equal(snap.segments.filter((s) => s.laserOn || s.sValue > 0 || (s.motionMode !== "G0" && s.feedRate > 2005)).length, 0);
    const bytes = snap.events.filter((e) => e.type === "realtime").map((e) => e.byte);
    for (const b of [0x21, 0x7e, 0x18, 0x91, 0x90, 0x9b, 0x99]) assert.ok(bytes.includes(b), b.toString(16));
    assert.deepEqual(bytes.filter((b) => b !== 0x3f), [0x21, 0x7e, 0x91, 0x90, 0x9b, 0x99, 0x21, 0x18]);
    assert.ok(snap.events.some((e) => e.type === "line" && e.line === "$H"));
    console.log("模拟机完整空跑", JSON.stringify({ passed: summary.passedScenarios, power: summary.powerSampleCount, feed: summary.feedSampleCount,
      wire: bytes.filter((b) => b !== 0x3f).map((b) => b.toString(16)), segments: snap.segments.length }));
  } finally {
    if (run.child.exitCode === null) run.child.kill("SIGKILL");
    await env.close();
  }
});

test("L2 从记住的串口取参数并脱敏，预检查询失败或缺少任务列表就阻断", async () => {
  const root = mkdtempSync(join(tmpdir(), "moss-l2-preflight-"));
  const port = "COM251";
  writeFileSync(join(root, "settings.json"), JSON.stringify({
    web_port: 32145, laser_verified_connection: { fields: { connection_mode: "serial", port, baudrate: 115200 } },
  }));
  try {
    for (const failure of ["http", "missing", "busy", "business", "handshake"]) {
      const routes = [];
      const fetchImpl = async (url, init) => {
        const route = new URL(url).pathname;
        assert.equal(new URL(url).port, "32145");
        routes.push(route);
        if (route === "/api/system/info") return Response.json({ success: true, result: {
          laser_bench_run_lease: true, laser_dry_run_enabled: true, laser_connected: true, dry_run_max_feed_mm_min: 2000,
        } });
        if (route === "/api/jobs/stop-targets") {
          const jobs = failure === "missing" ? undefined : failure === "busy" ? [{}] : [];
          return Response.json({ success: failure !== "business", result: { jobs } }, { status: failure === "http" ? 500 : 200 });
        }
        const body = JSON.parse(init.body);
        assert.equal(body.port, port);
        assert.equal(body.baudrate, 115200);
        assert.equal(body.connection_mode, "serial");
        return Response.json({ success: false, result: "设备未连接 " + port }, { status: 400 });
      };
      const outDir = join(root, failure);
      const res = await runDryRunBench({ runtimeDir: root, outDir, fetchImpl, log() {} });
      assert.ok(res.summary.precheckBlocked);
      assert.notEqual(res.exitCode, 0);
      assert.deepEqual(routes, ["/api/system/info", "/api/jobs/stop-targets", ...(failure === "handshake" ? ["/api/connection/check"] : [])]);
      for (const file of ["report.md", "steps.jsonl", "summary.json"]) assert.ok(!readFileSync(join(outDir, file), "utf8").includes(port));
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("隔离模拟机断连后不再点动，保留待确认停机和首屏警告", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 15 });
  try {
    env.sim.setFaults({ disconnectAfterLines: 6 });
    const outDir = join(env.tempRoot, "out-disconnect");
    const res = await runDryRunBench({
      url: env.host.baseUrl, runtimeDir: env.runtimeDir, outDir, ...env.connOpts,
      scenarios: ["dryrun_text_small", "dryrun_jog_and_return_origin"], installSignalHandlers: false, log() {},
    });
    assert.notEqual(res.exitCode, 0);
    assert.equal(res.summary.scenarios.length, 1);
    assert.equal(res.summary.scenarios[0].status, "failed");
    assert.equal(res.summary.unconfirmedStop, true);
    assert.ok(readFileSync(join(outDir, "report.md"), "utf8").split("\n")[2].includes(warning));
    const fault = env.sim.events.findIndex((e) => e.type === "fault" && e.fault === "disconnect");
    assert.ok(fault >= 0);
    // 一次 TCP 收包可能包含多行。故障注入在包内触发，实际 close 以 disconnect 事件为准。
    const original = env.sim.events[fault].connId;
    const closed = env.sim.events.findIndex((e) => e.type === "disconnect" && e.connId === original);
    assert.ok(closed > fault);
    assert.deepEqual(env.sim.events.filter((e, i) => (i > closed || e.connId > original) && e.type === "line" && isMotionGcodeLine(e.line)), []);
    assert.ok((await api(env, "/api/jobs/stop-targets")).jobs.some((j) => j.state === "unknown"));
  } finally {
    await env.close();
  }
});

test("隔离模拟机仅选禁用回零时未测，未执行运动", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ profile: { homingEnabled: false } });
  try {
    const result = await runDryRunBench({ url: env.host.baseUrl, runtimeDir: env.runtimeDir, ...env.connOpts,
      scenarios: ["dryrun_home"], installSignalHandlers: false, log() {} });
    assert.equal(result.exitCode, 3);
    assert.equal(result.summary.notTestedScenarios, 1);
    assert.equal(result.summary.passedScenarios, 0);
    assert.equal(env.sim.lines.some((l) => isMotionGcodeLine(l.line)), false);
  } finally {
    await env.close();
  }
});

// 真实 HTTP 中继只转发宿主请求和响应。断网时同时切断已有连接和后续心跳，
// 设备通道依然连接模拟机，故可独立查证停机字节。另有设备自身 TCP 断连测试。
async function benchRelay(env) {
  let lease, online = true;
  const upstream = new Set();
  const server = http.createServer((req, res) => {
    if (!online) return req.destroy();
    lease = req.headers["x-moss-bench-run"] ?? lease;
    const forward = http.request(env.host.baseUrl + req.url, {
      method: req.method, headers: { ...req.headers, host: new URL(env.host.baseUrl).host },
    }, (reply) => {
      res.writeHead(reply.statusCode, reply.headers);
      reply.pipe(res);
    });
    upstream.add(forward);
    forward.on("close", () => upstream.delete(forward));
    forward.on("error", () => res.destroy());
    req.pipe(forward);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  function cut() {
    online = false;
    server.closeAllConnections();
    for (const req of upstream) req.destroy();
  }
  return {
    get lease() { return lease; },
    port: server.address().port,
    cut,
    async close() { cut(); await new Promise((resolve) => server.close(resolve)); },
  };
}

const interruptionCases = {
  framing: "dryrun_framing",
  send: "dryrun_text_small",
  jog: "dryrun_jog_and_return_origin",
  home: "dryrun_home",
  resume: "dryrun_cancel_and_resume",
  override: "dryrun_live_override",
};

async function interruptAt(point, kind) {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 55, faults: { motionAfterAckMs: 6000 } });
  const relay = await benchRelay(env);
  const run = launchBench(env, interruptionCases[point], { port: relay.port, direct: kind === "SIGKILL" });
  const { sim } = env;
  try {
    if (point === "resume") {
      await confirmSimulatedCheckpoint(env, run);
    }
    const from = point === "resume" ? sim.events.findIndex((e) => e.byte === 0x18) + 1 : 0;
    const reached = await waitForCondition(() => {
      const part = sim.events.slice(from);
      const ack = part.find((e) => e.type === "motion_ack" && isMotionGcodeLine(e.line));
      if (!ack || !["Run", "Home"].includes(sim.snapshot().machine.state)) return false;
      if (point === "override" && !part.some((e) => e.byte === 0x99)) return false;
      if (point === "framing" && !part.some((e) => e.byte === 0x7e)) return false;
      return ack;
    }, 6000, 8);
    assert.ok(reached, `${point} 未进入运动窗口 ${run.output()} ${JSON.stringify(sim.lines.slice(-6).map((l) => l.line))}`);
    const streaming = ["send", "resume", "override"].includes(point);
    const marker = sim.events.length;
    const at = Date.now();
    const headers = { "X-Moss-Bench": "dryrun", "X-Moss-Bench-Run": relay.lease };
    assert.ok(relay.lease);
    if (kind === "estop") {
      await api(env, "/api/safe-action", { action: "emergency_stop", host: sim.host, telnet_port: sim.port, connection_mode: "network" });
    } else if (kind === "network") {
      relay.cut();
    } else if (kind === "device") {
      sim.disconnectClients();
    } else {
      if (kind === "SIGINT") {
        run.interrupt();
        run.interrupt();
      } else {
        assert.ok(run.child.kill(kind));
      }
    }
    const reset = await waitForCondition(() => sim.events.slice(marker).find((e) =>
      e.type === "realtime" && e.byte === 0x18 && (kind === "device" ? e.connId > reached.connId : e.connId === reached.connId)), 8000);
    assert.ok(reset, `${point} ${kind} 未收到 0x18 ${run.output()}`);
    const result = await run.done;
    assert.notEqual(result.code, 0, run.output());
    if (kind === "SIGKILL") {
      assert.equal(result.signal, "SIGKILL");
      assert.ok(!existsSync(join(run.outDir, "summary.json")));
    } else {
      const summary = JSON.parse(readFileSync(join(run.outDir, "summary.json")));
      assert.equal(summary.unconfirmedStop, true, JSON.stringify(summary));
      for (const dir of [run.archive, run.outDir]) {
        assert.ok(readFileSync(join(dir, "report.md"), "utf8").split("\n")[2].includes(warning), run.output());
      }
      if (kind === "SIGINT") {
        assert.equal(summary.interruptedSignal, "IPC");
        assert.ok(readStepsJsonl(run.outDir).some((s) => s.route === "/api/bench/run/end"));
      }
    }
    const state = await api(env, "/api/bench/run/status", {}, headers);
    assert.equal(state.valid, false);
    assert.equal(state.stopped, false);
    assert.ok(state.actions.length > 0 && state.actions.some((a) => !a.stopped));
    const expected = { estop: "estop", SIGINT: "ended", SIGKILL: "heartbeat_timeout", network: "heartbeat_timeout" };
    if (kind === "device") {
      assert.equal(state.reason, "result_unknown");
      const received = sim.serialLog.filter((r) => r.connId === reset.connId && r.dir === "rx");
      assert.deepEqual(received.map((r) => r.hex), ["18"]);
    } else {
      assert.equal(state.reason, expected[kind]);
    }
    if (kind === "SIGKILL" || kind === "network") assert.ok(reset.tsMs - at >= 1700, "须实际等待心跳过期");
    const denied = await fetch(env.host.baseUrl + "/api/safe-action", {
      method: "POST", headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify({ action: "home", confirmed: true, host: sim.host, telnet_port: sim.port, connection_mode: "network" }),
    });
    assert.equal(denied.status, 409);
    assert.match((await denied.json()).detail.error_code, /^bench_run_(revoked|expired)$/);
    // 从实收 0x18 起至少再观察 1.5 秒（超过 25 个 ACK 周期），覆盖原通道和后来打开的连接。
    await new Promise((resolve) => setTimeout(resolve, Math.max(0, reset.tsMs + 1500 - Date.now())));
    const resetIndex = sim.events.indexOf(reset);
    const beforeReset = sim.events.slice(marker, resetIndex);
    const advancing = beforeReset.filter((e) => e.type === "motion_ack").length;
    if (streaming && (kind === "SIGKILL" || kind === "network")) {
      assert.ok(advancing >= 3, "租约过期前必须仍有多行运动回 ACK，不能靠冻结作业通过");
      assert.ok(beforeReset.some((e) => e.type === "line" && isMotionGcodeLine(e.line)), "在途发送没有继续推进");
    }
    assert.deepEqual(beforeReset.filter((e) => e.byte === 0x7e || isOverrideRealtimeByte(e.byte)), []);
    const hold = beforeReset.findIndex((e) => e.byte === 0x21);
    if (hold >= 0) {
      assert.deepEqual(beforeReset.slice(hold + 1).filter((e) => e.type === "line" && isMotionGcodeLine(e.line)), [],
        "保持后到复位前不得再发运动行");
    }
    const extra = sim.events.slice(resetIndex + 1).filter((e) => e.type === "line" && isMotionGcodeLine(e.line)
      || e.type === "realtime" && (e.byte === 0x7e || isOverrideRealtimeByte(e.byte)));
    assert.deepEqual(extra, [], "收到 0x18 后不允许出现新运动、继续或倍率字节");
    assert.ok(sim.serialLog.some((l) => l.dir === "rx" && l.tsMs >= at && l.connId === reset.connId && l.hex.split(" ").includes("18")));
    const log = readFileSync(join(env.host.mossDir(), "logs", "app", "moss.log"), "utf8");
    const benchLines = log.split(/\r?\n/).filter((line) => line.includes("[laser-bench]"));
    assert.ok(benchLines.some((line) => line.endsWith(`空跑授权作废，原因 ${state.reason}`)), "缺少本轮作废原因");
    assert.ok(benchLines.every((line) => !line.includes(relay.lease) && !line.includes(sim.host)), "空跑日志泄露了授权编号或设备地址");
    const jobs = (await api(env, "/api/jobs/stop-targets")).jobs;
    assert.ok(jobs.some((j) => j.state === "unknown" && j.job_id === state.actions.at(-1).job_id), JSON.stringify(jobs));
    console.log(`空跑中断 ${point} ${kind} ${state.reason} 0x18=${reset.tsMs - at}ms 停前运动ACK=${advancing} 后续运动=${extra.length} 待确认=1`);
  } finally {
    if (run.child.exitCode === null && !run.child.signalCode) run.child.kill("SIGKILL");
    await relay.close();
    await env.close();
  }
}

describe("隔离空跑中断", { concurrency: 4 }, () => {
  for (const point of Object.keys(interruptionCases)) {
    test(`设备断线重连只发急停 ${point}`, isolatedOnly, () => interruptAt(point, "device"));
    for (const kind of ["estop", "SIGINT", "SIGKILL", "network"]) {
      test(`空跑中断矩阵 ${point} ${kind}`, isolatedOnly, () => interruptAt(point, kind));
    }
  }
});

test("持续回 ACK 的模拟机上强杀脚本，租约到期后结束在途流且停机后零写入", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 55 });
  const relay = await benchRelay(env);
  const run = launchBench(env, "dryrun_text_small", { port: relay.port, direct: true });
  try {
    const { sim } = env;
    const advancing = await waitForCondition(() => sim.lines.filter((l) => isMotionGcodeLine(l.line)).length >= 10);
    assert.ok(advancing, run.output());
    const at = Date.now();
    const marker = sim.events.length;
    run.child.kill("SIGKILL");
    assert.equal((await run.done).signal, "SIGKILL");
    const reset = await waitForCondition(() => sim.events.slice(marker).find((e) => e.byte === 0x18), 6000);
    assert.ok(reset, "活动流未收到急停");
    const headers = { "X-Moss-Bench": "dryrun", "X-Moss-Bench-Run": relay.lease };
    const state = await api(env, "/api/bench/run/status", {}, headers);
    assert.equal(state.reason, "heartbeat_timeout");
    assert.equal(state.stopped, false);
    await new Promise((resolve) => setTimeout(resolve, 1500));
    const after = sim.events.slice(marker);
    const hold = after.findIndex((e) => e.byte === 0x21);
    assert.ok(hold >= 0 && after.indexOf(reset) > hold);
    const extra = after.slice(hold).filter((e) => e.type === "line" || e.byte === 0x7e || isOverrideRealtimeByte(e.byte));
    assert.deepEqual(extra, []);
    const inflight = after.slice(0, hold).filter((e) => e.type === "line" && isMotionGcodeLine(e.line)).length;
    assert.ok(inflight > 0, "需实际覆盖仍能继续发送的在途作业");
    assert.ok(reset.tsMs - at < 4500, "心跳超时后应在停止预算内发出复位");
    console.log(`连续流 SIGKILL 复位=${reset.tsMs - at}ms 租约剩余时间内在途运动行=${inflight} 停止后新写入=0`);
  } finally {
    if (run.child.exitCode === null && !run.child.signalCode) run.child.kill("SIGKILL");
    await relay.close();
    await env.close();
  }
});

test("计划取消无可靠断点时只报未测，现场确认后不冒发续雕", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 22, profile: { useLineNumbers: false } });
  const run = launchBench(env, "dryrun_cancel_and_resume");
  try {
    await confirmSimulatedCheckpoint(env, run);
    assert.equal((await run.done).code, 3, run.output());
    const summary = JSON.parse(readFileSync(join(run.outDir, "summary.json")));
    assert.equal(summary.notTestedScenarios, 1);
    assert.equal(summary.passedScenarios, 0);
    assert.equal(summary.unconfirmedStop, false);
    assert.equal(readStepsJsonl(run.outDir).some((s) => s.request?.action === "resume"), false);
  } finally {
    if (run.child.exitCode === null) run.child.kill("SIGKILL");
    await env.close();
  }
});

test("取消后现场确认前中断，旧授权不得继续运动", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 25 });
  const run = launchBench(env, "dryrun_cancel_and_resume");
  try {
    const reset = await waitForCondition(() => env.sim.events.find((e) => e.byte === 0x18));
    assert.ok(reset, run.output());
    run.interrupt();
    assert.notEqual((await run.done).code, 0);
    assert.ok(readFileSync(join(run.outDir, "report.md"), "utf8").split("\n")[2].includes(warning));
    assert.ok(!readStepsJsonl(run.outDir).some((s) => s.request?.action === "resume"));
    assert.deepEqual(env.sim.events.slice(env.sim.events.indexOf(reset) + 1).filter((e) =>
      e.type === "line" && isMotionGcodeLine(e.line) || e.byte === 0x7e || isOverrideRealtimeByte(e.byte)), []);
  } finally {
    if (run.child.exitCode === null) run.child.kill("SIGKILL");
    await env.close();
  }
});

test("真实后端预检后关闭空跑，倍率失败当场结束且不再发运动", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 25 });
  const attempted = [];
  try {
    const result = await runDryRunBench({
      url: env.host.baseUrl, runtimeDir: env.runtimeDir, ...env.connOpts, installSignalHandlers: false, log() {},
      scenarios: ["dryrun_live_override", "dryrun_cancel_and_resume"],
      fetchImpl: async (url, opts) => {
        const body = opts.body && JSON.parse(opts.body);
        const route = new URL(url).pathname;
        if (isMotionOrControlRequest(opts.method, route, body)) attempted.push(body.action);
        if (body?.action === "feed_override_reset") {
          await api(env, "/api/settings", { laser_dry_run_enabled: false });
        }
        return fetch(url, opts);
      },
    });
    assert.notEqual(result.exitCode, 0);
    assert.equal(result.summary.scenarios[0].status, "failed");
    assert.equal(result.summary.runs[0].reason, "dry_run_closed");
    assert.deepEqual(attempted, ["confirm_send", "feed_override_plus_10", "feed_override_reset"]);
    assert.deepEqual(env.sim.events.filter((e) => e.type === "realtime" && isOverrideRealtimeByte(e.byte)).map((e) => e.byte), [0x91]);
    assert.ok(env.sim.events.some((e) => e.byte === 0x18));
  } finally {
    await env.close();
  }
});

test("走边框先结束而没能暂停继续时如实报未测", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 1 });
  try {
    const result = await runDryRunBench({
      url: env.host.baseUrl, runtimeDir: env.runtimeDir, ...env.connOpts, installSignalHandlers: false, log() {},
      scenarios: ["dryrun_framing"],
      fetchImpl: async (url, opts) => {
        if (url.endsWith("/api/bench/run/status")) await new Promise((resolve) => setTimeout(resolve, 450));
        return fetch(url, opts);
      },
    });
    assert.equal(result.summary.notTestedScenarios, 1, JSON.stringify(result.summary));
    assert.equal(result.exitCode, 3);
    assert.ok(!env.sim.events.some((e) => e.byte === 0x21 || e.byte === 0x7e));
  } finally {
    await env.close();
  }
});

test("真实模拟机发送轮询超时后立即结束，后续回零不得启动", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost({ ackDelayMs: 20, faults: { freezeAfterLines: 6 } });
  try {
    const result = await runDryRunBench({
      url: env.host.baseUrl, runtimeDir: env.runtimeDir, ...env.connOpts, installSignalHandlers: false, log() {},
      scenarios: ["dryrun_text_small", "dryrun_home"], pollTimeoutMs: 320,
    });
    assert.match(result.summary.abortReason, /超时/);
    assert.equal(result.summary.unconfirmedStop, true);
    assert.ok(!env.sim.lines.some((l) => l.line === "$H"));
    assert.ok(env.sim.events.some((e) => e.byte === 0x18));
  } finally {
    await env.close();
  }
});

test("点动前设备转为 Run，未发动作如实报告且不误报本轮仍在运动", isolatedOnly, async () => {
  const env = await setupIsolatedDryRunHost();
  try {
    const outDir = join(env.tempRoot, "not-sent");
    const result = await runDryRunBench({
      url: env.host.baseUrl, runtimeDir: env.runtimeDir, ...env.connOpts, outDir, installSignalHandlers: false, log() {},
      scenarios: ["dryrun_jog_and_return_origin", "dryrun_home"],
      fetchImpl: (url, opts) => {
        if (url.endsWith("/api/safe-action") && JSON.parse(opts.body).action === "relative_move") env.sim.setState("Run");
        return fetch(url, opts);
      },
    });
    assert.equal(result.exitCode, 1);
    assert.equal(result.summary.scenarios.length, 1);
    assert.equal(result.summary.unconfirmedStop, false);
    assert.equal(result.summary.runs[0].reason, "not_sent");
    assert.deepEqual(result.summary.runs[0].actions, []);
    const report = readFileSync(join(outDir, "report.md"), "utf8");
    assert.match(report, /没有发送/);
    assert.ok(!report.includes(warning));
    assert.equal(env.sim.lines.some((l) => isMotionGcodeLine(l.line)), false);
    assert.equal(env.sim.events.some((e) => e.byte === 0x18), false);
  } finally {
    await env.close();
  }
});
