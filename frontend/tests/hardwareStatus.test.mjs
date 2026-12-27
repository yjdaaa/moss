import test from "node:test";
import assert from "node:assert/strict";
import {
  externalMachineBusyReason,
  formatLiveMachineMetrics,
  hardwarePillView,
  isExternalMachineBusy,
  normalizeLiveMachineStatus,
} from "../src/state/hardwareStatus.js";
import { resolveHeadJogGuard } from "../src/shared/device/registrationState.js";

test("顶栏雕刻机胶囊：显示已连接/未连接状态与时间，尚未连接为中性灰 off 不误用故障红", () => {
  const unprobed = hardwarePillView({ connected: false, summary: "未连接" });
  assert.equal(unprobed.text, "雕刻机 · 未连接");
  assert.equal(unprobed.tone, "off", "尚未连接应使用中性 off 色调而非红色故障态");
  assert.equal(hardwarePillView(null).online, false);
  assert.equal(hardwarePillView(null).tone, "off");
  const at = new Date(2026, 9, 14, 9, 5, 7).getTime();
  const ok = hardwarePillView({ connected: true, mode: "serial", summary: "x", checkedAt: at });
  assert.equal(ok.online, true);
  assert.equal(ok.tone, "ok");
  assert.equal(ok.text, "雕刻机 · 已连接");
  assert.match(ok.title, /09:05:07/);
  assert.match(ok.title, /USB 串口/);
  const bad = hardwarePillView({ connected: false, summary: "连接超时", checkedAt: at });
  assert.equal(bad.tone, "bad", "连接失败或掉线才显示红色告警态");
  assert.equal(bad.text, "雕刻机 · 未连接");
  assert.match(bad.title, /连接超时/);
  const unknown = hardwarePillView({ connected: null, summary: "任务进行中", checkedAt: at });
  assert.equal(unknown.online, false);
  assert.equal(unknown.tone, "warn");
  assert.equal(unknown.text, "雕刻机 · 状态未知");
  assert.match(unknown.title, /任务进行中/);
});

test("多设备同连实时动态：空闲保持“雕刻机 · 已连接”，运行/移头/SD/暂停/报警实时同步并锁定旁观设备误发", () => {
  const at = new Date(2026, 11, 8, 10, 0, 0).getTime();
  const idleLive = normalizeLiveMachineStatus({
    state: "Idle",
    activity: "idle",
    busy: false,
    non_idle: false,
    local_active: false,
    label_zh: "空闲就绪",
    mpos: [0, 0, 0],
    feed_rate: 0,
    spindle_speed: 0,
    raw: "<Idle|MPos:0.000,0.000,0.000|FS:0,0>",
  });
  const idlePill = hardwarePillView({
    connected: true,
    mode: "network",
    checkedAt: at,
    liveStatus: idleLive,
  });
  assert.equal(idlePill.text, "雕刻机 · 已连接");
  assert.equal(isExternalMachineBusy({ connected: true, liveStatus: idleLive }, false), false);

  const runLive = normalizeLiveMachineStatus({
    state: "Run",
    activity: "busy",
    busy: true,
    non_idle: true,
    local_active: false,
    label_zh: "正在加工",
    mpos: [35.2, 18.4, 0],
    feed_rate: 1600,
    spindle_speed: 900,
    raw: "<Run|MPos:35.200,18.400,0.000|FS:1600,900>",
  });
  assert.equal(formatLiveMachineMetrics(runLive), "X 35.2 / Y 18.4 mm · 速度 1600 mm/min · 功率 S900");
  const runPill = hardwarePillView({
    connected: true,
    mode: "network",
    checkedAt: at,
    liveStatus: runLive,
  });
  assert.equal(runPill.text, "雕刻机 · 加工中");
  assert.equal(runPill.tone, "ok");
  assert.match(runPill.title, /X 35\.2 \/ Y 18\.4 mm/);
  assert.match(runPill.title, /功率 S900/);
  assert.equal(isExternalMachineBusy({ connected: true, liveStatus: runLive }, false), true);
  assert.match(externalMachineBusyReason({ connected: true, liveStatus: runLive }), /正在加工/);

  const jogGuardBusy = resolveHeadJogGuard({
    connectionForm: { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" },
    connectionStatus: { connected: true, checkedAt: at, liveStatus: runLive },
  });
  assert.equal(jogGuardBusy.disabled, true);
  assert.equal(jogGuardBusy.code, "external_busy");

  const sdLive = normalizeLiveMachineStatus({
    state: "Run",
    activity: "busy",
    busy: true,
    non_idle: true,
    local_active: false,
    label_zh: "正在执行 SD 脱机加工 (48%)",
    sd_percent: 47.8,
  });
  assert.equal(
    hardwarePillView({ connected: true, mode: "serial", checkedAt: at, liveStatus: sdLive }).text,
    "雕刻机 · SD 加工 48%",
  );

  const alarmLive = normalizeLiveMachineStatus({
    state: "Alarm",
    activity: "alarm",
    busy: false,
    non_idle: true,
    local_active: false,
    label_zh: "处于报警锁定",
  });
  const alarmPill = hardwarePillView({ connected: true, mode: "serial", checkedAt: at, liveStatus: alarmLive });
  assert.equal(alarmPill.text, "雕刻机 · 报警");
  assert.equal(alarmPill.tone, "bad");
  assert.equal(
    isExternalMachineBusy({ connected: true, liveStatus: alarmLive }, false),
    false,
    "报警态不锁死移头面板，确保用户仍可点解除报警 $X 与机械回零 $H",
  );
  const jogGuardAlarm = resolveHeadJogGuard({
    connectionForm: { connection_mode: "serial", port: "COM9", baudrate: "115200" },
    connectionStatus: { connected: true, checkedAt: at, liveStatus: alarmLive },
  });
  assert.equal(jogGuardAlarm.disabled, false);
});
