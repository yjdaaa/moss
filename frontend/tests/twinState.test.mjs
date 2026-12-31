import { readPageSource } from "./pageSource.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import { ssrLoadModule } from "./_viteSsr.mjs";
import * as twinMod from "../src/features/twin/twinState.js";
import {
  parseGcodeWords,
  parseGcodeToolpath,
  resolvePoseAtLine,
  resolvePoseAtProgress,
  parseGrblStatusReport,
  resolveMachineWorkspace,
  resolveTwinHeadPose,
  resolveTwinHasZAxis,
  resolveTwinSafetySwitchStatus,
  isLinearSpeedMap,
  describeMachinePeripherals,
  NONLINEAR_SPEED_MAP_WARNING,
  canResetTwinToDemo,
  YISU_V1_PROFILE,
  buildTwinConnectionPayload,
  TWIN_MATERIAL_STORAGE_KEY,
  saveTwinMaterialConfig,
} from "../src/features/twin/twinState.js";

test("parseGcodeWords 忽略注释与系统指令并提取模态参数", () => {
  assert.deepEqual(parseGcodeWords("; header comment"), []);
  assert.deepEqual(parseGcodeWords("$H"), []);
  assert.deepEqual(parseGcodeWords("G1 X12.5 Y-3.2 F1200 S800 (cut line)"), [
    { letter: "G", value: 1 },
    { letter: "X", value: 12.5 },
    { letter: "Y", value: -3.2 },
    { letter: "F", value: 1200 },
    { letter: "S", value: 800 },
  ]);
});

test("parseGcodeToolpath 正确区分 G0 空移与 G1 出光段并计算包络与行索引", () => {
  const sampleGcode = [
    "; MOSS laser job",
    "G90",
    "M5 S0",
    "G0 X10 Y20",
    "M3 S600",
    "G1 X50 Y20 F1200",
    "G1 X50 Y45 S900",
    "M5",
    "G0 X0 Y0",
  ].join("\n");

  const tp = parseGcodeToolpath(sampleGcode, { powerScale: 1000 });
  assert.equal(tp.totalLines, 9);
  assert.equal(tp.segments.length, 4);
  assert.equal(tp.laserLineCount, 2);

  // 第 1 段：G0 空移 (0,0) -> (10,20)，不出光
  assert.equal(tp.segments[0].mode, "G0");
  assert.equal(tp.segments[0].laserOn, false);
  assert.deepEqual(tp.segments[0].to, { x: 10, y: 20, z: 0 });

  // 第 2 段：G1 雕刻 (10,20) -> (50,20)，S=600 出光
  assert.equal(tp.segments[1].mode, "G1");
  assert.equal(tp.segments[1].laserOn, true);
  assert.equal(tp.segments[1].power, 600);
  assert.equal(tp.segments[1].powerRatio, 0.6);
  assert.equal(tp.segments[1].lengthMm, 40);

  // 第 3 段：G1 雕刻 (50,20) -> (50,45)，S=900 出光
  assert.equal(tp.segments[2].laserOn, true);
  assert.equal(tp.segments[2].powerRatio, 0.9);
  assert.equal(tp.segments[2].lengthMm, 25);

  // 第 4 段：M5 后 G0 回原点，不出光
  assert.equal(tp.segments[3].laserOn, false);
  assert.deepEqual(tp.segments[3].to, { x: 0, y: 0, z: 0 });

  assert.equal(tp.bounds.minX, 0);
  assert.equal(tp.bounds.maxX, 50);
  assert.equal(tp.bounds.minY, 0);
  assert.equal(tp.bounds.maxY, 45);
  assert.equal(tp.cutLengthMm, 65);

  // 按行号定位（模拟 JobWorker lines_sent = 6，即第 6 行 G1 X50 Y20 执行完毕）
  const poseAt6 = resolvePoseAtLine(tp, 6);
  assert.equal(poseAt6.x, 50);
  assert.equal(poseAt6.y, 20);
  assert.equal(poseAt6.laserOn, true);
  assert.equal(poseAt6.completedSegmentCount, 2);

  // 验证 G-code 真实雕刻时长推算：
  // 第 2 段 40mm @ F1200 (20mm/s) = 2.0s；第 3 段 25mm @ F1200 (20mm/s) = 1.25s => cutSeconds = 3.25s
  assert.equal(Number(tp.cutSeconds.toFixed(2)), 3.25);
  assert.equal(Number((tp.cutSeconds + tp.rapidSeconds).toFixed(4)), Number(tp.estimatedSeconds.toFixed(4)));

  // 按连续时间进度插值定位（严格 1:1 对应物理雕刻时长）
  const poseHalf = resolvePoseAtProgress(tp, 0.5);
  assert.equal(poseHalf.x > 0, true);
  assert.equal(poseHalf.progressRatio, 0.5);
  assert.equal(Number(poseHalf.elapsedSeconds.toFixed(4)), Number((tp.estimatedSeconds * 0.5).toFixed(4)));
  assert.equal(
    Number((poseHalf.elapsedSeconds + poseHalf.remainingSeconds).toFixed(4)),
    Number(tp.estimatedSeconds.toFixed(4)),
  );
});

test("parseGcodeToolpath 支持 G91 相对坐标与 G92 原点偏移（不瞬移物理位置）", () => {
  const gcode = [
    "G90",
    "G0 X10 Y10",
    "G91",
    "M3 S500",
    "G1 X5 Y-5 F600",
    "G92 X0 Y0",
    "G90",
    "G1 X20 Y10",
  ].join("\n");

  const tp = parseGcodeToolpath(gcode);
  assert.equal(tp.segments.length, 3);
  assert.deepEqual(tp.segments[1].to, { x: 15, y: 5, z: 0 });
  assert.deepEqual(tp.segments[2].from, { x: 15, y: 5, z: 0 });
  assert.deepEqual(tp.segments[2].to, { x: 35, y: 15, z: 0 });
});

test("parseGrblStatusReport 解析 MPos、WCO 换算 WPos、缓冲 Bf、转速功率 FS 与阻塞引脚 Pn", () => {
  const raw = "<Run|MPos:42.500,18.250,0.000|Bf:14,120|FS:1500,850|Pn:XD|WCO:2.500,8.250,0.000|Ov:100,100,100>";
  const parsed = parseGrblStatusReport(raw);
  assert.equal(parsed.online, true);
  assert.equal(parsed.baseState, "Run");
  assert.deepEqual(parsed.mpos, { x: 42.5, y: 18.25, z: 0 });
  assert.deepEqual(parsed.wpos, { x: 40, y: 10, z: 0 });
  assert.deepEqual(parsed.bf, { plannerFree: 14, rxBufferFree: 120 });
  assert.deepEqual(parsed.fs, { feedRate: 1500, spindlePower: 850 });
  assert.equal(parsed.pins.hasBlockingPin, true);
  assert.equal(parsed.pins.active.length, 2);

  const offline = parseGrblStatusReport("");
  assert.equal(offline.online, false);
  assert.equal(offline.state, "Offline");
});

test("resolveMachineWorkspace 与 resolveTwinHeadPose 正确处理翼宿 V1.0 默认行程 (100×100mm)、1:1 刀路尺寸同步、自定义外框与材料内文字位置钳制", () => {
  const defaultWs = resolveMachineWorkspace(null, { widthMm: 80, heightMm: 60, maxX: 80, maxY: 60 }, null);
  assert.equal(defaultWs.xTravelMm, 100);
  assert.equal(defaultWs.yTravelMm, 100);
  assert.equal(defaultWs.zTravelMm, 20);
  assert.equal(defaultWs.hasHardwareLimits, false);
  assert.equal(defaultWs.modelName, YISU_V1_PROFILE.modelName);
  // 默认 1:1 同步 G-code 刀路包络尺寸，不额外膨胀
  assert.equal(defaultWs.material.widthMm, 80);
  assert.equal(defaultWs.material.heightMm, 60);
  assert.equal(defaultWs.offsetX, 0);
  assert.equal(defaultWs.offsetY, 0);
  assert.equal(defaultWs.textOffsetX, 0);
  assert.equal(defaultWs.textOffsetY, 0);

  // 自定义材料外框尺寸、台面起点坐标 (X0, Y0) 与雕刻文字在材料内位置 (textOffsetX, textOffsetY)
  const customWs = resolveMachineWorkspace(
    { x_travel_mm: 100, y_travel_mm: 100, z_travel_mm: 20, from_hardware: true },
    { widthMm: 50, heightMm: 40, maxX: 50, maxY: 40 },
    { material: "亚克力", thickness_mm: 5, width_mm: 50, height_mm: 40 },
    { autoSize: false, widthMm: 70, heightMm: 60, offsetX: 15, offsetY: 20, textOffsetX: 10, textOffsetY: 12 },
  );
  assert.equal(customWs.hasHardwareLimits, true);
  assert.equal(customWs.xTravelMm, 100);
  assert.equal(customWs.yTravelMm, 100);
  assert.equal(customWs.material.name, "亚克力");
  assert.equal(customWs.material.thicknessMm, 5);
  assert.equal(customWs.material.widthMm, 70);
  assert.equal(customWs.material.heightMm, 60);
  assert.equal(customWs.offsetX, 15);
  assert.equal(customWs.offsetY, 20);
  assert.equal(customWs.material.maxTextOffsetX, 20); // 70 - 50
  assert.equal(customWs.material.maxTextOffsetY, 20); // 60 - 40
  assert.equal(customWs.textOffsetX, 10);
  assert.equal(customWs.textOffsetY, 12);
  assert.equal(customWs.toolpathOffsetX, 25); // 15 + 10
  assert.equal(customWs.toolpathOffsetY, 32); // 20 + 12

  // 边界钳制：无论怎么调 textOffsetX/Y 或缩小材料宽高，雕刻文字都绝不超出材料外框
  const clampedWs = resolveMachineWorkspace(
    { x_travel_mm: 100, y_travel_mm: 100, z_travel_mm: 20 },
    { minX: 0, maxX: 40, minY: 0, maxY: 15, widthMm: 40, heightMm: 15 },
    null,
    { autoSize: false, widthMm: 80, heightMm: 60, offsetX: 10, offsetY: 10, textOffsetX: 999, textOffsetY: -50 },
  );
  assert.equal(clampedWs.material.maxTextOffsetX, 40); // 80 - 40
  assert.equal(clampedWs.material.maxTextOffsetY, 45); // 60 - 15
  assert.equal(clampedWs.textOffsetX, 40); // 999 被钳制在材料右边界 40
  assert.equal(clampedWs.textOffsetY, 0); // -50 被钳制在材料下边界 0
  assert.equal(clampedWs.toolpathOffsetX, 50); // 10 + 40，文字右边缘恰好 = 50 + 40 = 90 = 材料右边缘 (10 + 80)
  assert.equal(clampedWs.toolpathOffsetY, 10);

  // 自由调节材料宽高：即使将材料宽高调得比原始 G-code 刀路包络小，也能自由生效并自动计算刀路跟随缩放比 toolpathScaleX/Y
  const shrunkMatWs = resolveMachineWorkspace(
    { x_travel_mm: 100, y_travel_mm: 100, z_travel_mm: 20 },
    { minX: 0, maxX: 45, minY: 0, maxY: 20, widthMm: 45, heightMm: 20 },
    null,
    { autoSize: false, widthMm: 20, heightMm: 10, textOffsetX: 30, textOffsetY: 30 },
  );
  assert.equal(shrunkMatWs.material.widthMm, 20);
  assert.equal(shrunkMatWs.material.heightMm, 10);
  assert.equal(shrunkMatWs.toolpathScaleX, Number((20 / 45).toFixed(4)));
  assert.equal(shrunkMatWs.toolpathScaleY, 0.5);
  assert.equal(shrunkMatWs.textOffsetX, 0);
  assert.equal(shrunkMatWs.textOffsetY, 0);

  const simPose = { x: 12, y: 24, z: 0, laserOn: true, power: 700, powerRatio: 0.7, feedRate: 1200 };
  const telemetry = parseGrblStatusReport("<Idle|MPos:5.000,6.000,0.000|FS:0,0>");

  const fromSim = resolveTwinHeadPose({ driveMode: "sim", simPose, telemetry });
  assert.equal(fromSim.x, 12);
  assert.equal(fromSim.isLiveHardware, false);

  const fromTel = resolveTwinHeadPose({ driveMode: "telemetry", simPose, telemetry });
  assert.equal(fromTel.x, 5);
  assert.equal(fromTel.y, 6);
  assert.equal(fromTel.laserOn, false);
  assert.equal(fromTel.isLiveHardware, true);

  // job 运行态且收到 FluidNC $RI 自动上报的实时状态时，融合刀路进度与固件真实坐标
  const runTelemetry = parseGrblStatusReport("<Run|MPos:18.500,26.250,0.000|FS:1200,800>");
  const jobPose = { x: 10, y: 20, z: 0, laserOn: true, power: 600, powerRatio: 0.6, feedRate: 1000, completedSegmentCount: 3 };
  const fromJobLive = resolveTwinHeadPose({
    driveMode: "job",
    jobPose,
    telemetry: runTelemetry,
    jobRunning: true,
  });
  assert.equal(fromJobLive.x, 18.5);
  assert.equal(fromJobLive.y, 26.25);
  assert.equal(fromJobLive.power, 800);
  assert.equal(fromJobLive.feedRate, 1200);
  assert.equal(fromJobLive.completedSegmentCount, 3);
  assert.equal(fromJobLive.isLiveHardware, true);
  assert.equal(fromJobLive.sourceLabel, "加工同步 + 实机实时坐标");
  assert.doesNotMatch(fromJobLive.sourceLabel, /JobWorker|\$RI/);
  const fromJobOnly = resolveTwinHeadPose({ driveMode: "job", jobPose, telemetry: null, jobRunning: true });
  assert.equal(fromJobOnly.sourceLabel, "加工下发实时同步");
});

test("数字孪生：连接参数按模式隔离，页面内急停在非运行态不误带已完成 workflow job_id", () => {
  const serialConn = buildTwinConnectionPayload({
    mode: "serial",
    port: "COM5",
    baudrate: 115200,
    networkHost: "192.168.1.50",
    telnetPort: 23,
  });
  assert.deepEqual(serialConn, {
    connection_mode: "serial",
    port: "COM5",
    baudrate: 115200,
  });
  assert.equal("host" in serialConn, false);
  assert.equal("network_host" in serialConn, false);

  const netConn = buildTwinConnectionPayload({
    mode: "network",
    port: "COM5",
    baudrate: 115200,
    networkHost: "192.168.1.50",
    telnetPort: 2323,
  });
  assert.deepEqual(netConn, {
    connection_mode: "network",
    network_host: "192.168.1.50",
    host: "192.168.1.50",
    network_telnet_port: 2323,
    telnet_port: 2323,
  });
  assert.equal("port" in netConn, false);

});

test("数字孪生：安全开关状态仅根据后端真实 features 判定，缺特征记为 unknown 且绝不误报无限位开关；Z 轴不读不存在的 axes", () => {
  const offlineUnknown = resolveTwinSafetySwitchStatus({
    telemetry: { online: false },
    machineFeatures: null,
  });
  assert.equal(offlineUnknown.state, "unknown");
  assert.equal(offlineUnknown.text, "尚未读取控制器状态");
  assert.doesNotMatch(offlineUnknown.text, /无限位或控制开关/);

  const grblOnline = resolveTwinSafetySwitchStatus({
    telemetry: { online: true },
    machineFeatures: null,
  });
  assert.equal(grblOnline.state, "unknown");
  assert.equal(grblOnline.text, "开关配置未知 · 当前无触发信号");
  assert.doesNotMatch(grblOnline.text, /无限位或控制开关/);

  const oldBackendFeatures = resolveTwinSafetySwitchStatus({
    telemetry: { online: true },
    machineFeatures: { has_door: false, has_air_assist: false },
  });
  assert.equal(oldBackendFeatures.state, "unknown");
  assert.equal(oldBackendFeatures.text, "开关配置未知 · 当前无触发信号");
  assert.doesNotMatch(oldBackendFeatures.text, /无限位或控制开关/);

  const estopOnlyFluidnc = resolveTwinSafetySwitchStatus({
    telemetry: { online: true },
    machineFeatures: { has_door: false, has_estop_or_fault_pin: true },
  });
  assert.equal(estopOnlyFluidnc.state, "ok");
  assert.equal(estopOnlyFluidnc.text, "急停/故障输入正常 · 当前无触发信号");

  const doorAndEstopFluidnc = resolveTwinSafetySwitchStatus({
    telemetry: { online: true },
    machineFeatures: { has_door: true, has_estop_or_fault_pin: true },
  });
  assert.equal(doorAndEstopFluidnc.state, "ok");
  assert.equal(doorAndEstopFluidnc.text, "安全门、急停/故障输入正常 · 当前无触发信号");

  const neitherPinFluidnc = resolveTwinSafetySwitchStatus({
    telemetry: { online: true },
    machineFeatures: { has_door: false, has_estop_or_fault_pin: false },
  });
  assert.equal(neitherPinFluidnc.state, "unknown");
  assert.doesNotMatch(neitherPinFluidnc.text, /无限位或控制开关/);

  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: false },
      machineLimits: { z_travel_mm: YISU_V1_PROFILE.zTravelMm },
      telemetry: { wpos: { x: 0, y: 0, z: 0 }, mpos: { x: 0, y: 0, z: 0 } },
    }),
    false,
  );
  // z_travel_mm 等于翼宿默认值且实时坐标 Z 为 0 时，即使已同步硬件行程也判定为没有 Z 轴
  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: true },
      machineLimits: { z_travel_mm: YISU_V1_PROFILE.zTravelMm, from_hardware: true },
      telemetry: { wpos: { x: 12, y: 8, z: 0 }, mpos: { x: 12, y: 8, z: 0 } },
    }),
    false,
  );
  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: true },
      machineLimits: { z_travel_mm: 50, from_hardware: true },
      telemetry: { wpos: { x: 0, y: 0, z: 0 }, mpos: { x: 0, y: 0, z: 0 } },
    }),
    true,
  );
  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: false },
      machineLimits: { z_travel_mm: YISU_V1_PROFILE.zTravelMm },
      telemetry: { wpos: { x: 10, y: 20, z: -1.5 } },
    }),
    true,
  );
});

test("数字孪生运行态禁止切回演示刀路，且更新行程不在 setMachineLimits 回调内触发存储广播", () => {
  assert.equal(canResetTwinToDemo({ jobStatus: "sending", jobSendResult: null }), false);
  assert.equal(canResetTwinToDemo({ jobStatus: "running", jobSendResult: null }), false);
  assert.equal(canResetTwinToDemo({ jobStatus: "preview_ready", jobSendResult: { running: true } }), false);
  assert.equal(canResetTwinToDemo({ jobStatus: "preview_ready", jobSendResult: null }), true);
  assert.equal(canResetTwinToDemo({ jobStatus: "cancelled", jobSendResult: { running: false } }), true);
  assert.equal(canResetTwinToDemo({ jobStatus: "completed", jobSendResult: { running: false } }), true);

  const twinSource = readPageSource("features/twin/DeviceTwin.jsx");
  assert.match(twinSource, /<option value="" disabled=\{isJobRunning\}>/);
  assert.match(twinSource, /if \(!canResetTwinToDemo\(\{ jobStatus, jobSendResult \}\)\) return false;/);
  assert.doesNotMatch(
    twinSource,
    /setWorkspaceLimitsStore\(\s*\([^)]*\)\s*=>\s*\{[\s\S]*?(save|commit)ManualWorkspaceLimits/,
    "saveManualWorkspaceLimits / commitManualWorkspaceLimits 不能放在 setWorkspaceLimitsStore 状态回调内执行",
  );

  // H5: FluidNC 返回 features.axes 时优先按是否含 z 判定，无 features.axes（经典 GRBL）才回退启发式
  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: true },
      machineLimits: { z_travel_mm: 50, from_hardware: true },
      machineFeatures: { axes: ["x", "y"] },
      telemetry: { wpos: { x: 0, y: 0, z: 0 } },
    }),
    false,
    "FluidNC 仅配置 x/y 两轴时，即使 $132 有值也不显示 Z 轴",
  );
  assert.equal(
    resolveTwinHasZAxis({
      workspace: { hasHardwareLimits: true },
      machineLimits: { z_travel_mm: YISU_V1_PROFILE.zTravelMm, from_hardware: true },
      machineFeatures: { axes: ["x", "y", "z"] },
      telemetry: { wpos: { x: 0, y: 0, z: 0 } },
    }),
    true,
    "FluidNC 配置含 z 轴段时，即使 z_travel_mm 等于 20 且坐标为 0 也显示 Z 轴",
  );

  // H6: speed_map 线性判定与气泵接线展示
  assert.equal(isLinearSpeedMap("0=0% 1000=100%"), true);
  assert.equal(isLinearSpeedMap("0=0.00% 255=100.00%"), true);
  assert.equal(isLinearSpeedMap("0=0% 500=50% 1000=100%"), true);
  assert.equal(isLinearSpeedMap("0=0% 500=30% 1000=100%"), false);
  assert.equal(isLinearSpeedMap("0=10% 1000=100%"), false);
  assert.equal(isLinearSpeedMap("100=0% 1000=100%"), false);

  const linearPeriph = describeMachinePeripherals({
    has_air_assist: true,
    speed_map: "0=0% 1000=100%",
  });
  assert.equal(linearPeriph.airAssistLabel, "已接线");
  assert.equal(linearPeriph.speedMap, "0=0% 1000=100%");
  assert.equal(linearPeriph.speedMapWarning, "");

  const nonlinearPeriph = describeMachinePeripherals({
    has_air_assist: false,
    speed_map: "0=0% 500=35% 1000=100%",
  });
  assert.equal(nonlinearPeriph.airAssistLabel, "未接线");
  assert.equal(nonlinearPeriph.speedMapWarning, NONLINEAR_SPEED_MAP_WARNING);

  // N6：数字孪生删除偏移控件后，偏移恒为 0 并清除本地存储遗留的偏移键，修改材料宽高也不再写入 textOffsetX/Y
  const backing = new Map();
  const fakeStorage = {
    getItem: (k) => (backing.has(k) ? backing.get(k) : null),
    setItem: (k, v) => backing.set(k, String(v)),
    removeItem: (k) => backing.delete(k),
  };
  const saved = saveTwinMaterialConfig(
    {
      autoSize: false,
      widthMm: 90,
      heightMm: 70,
      thicknessMm: 3,
      offsetX: 5,
      offsetY: 8,
      textOffsetX: 25,
      textOffsetY: 18,
      contentOffsetX: 10,
    },
    { widthMm: 95, textOffsetX: 30, textOffsetY: 20 },
    fakeStorage,
  );
  assert.equal(saved.widthMm, 95);
  assert.equal(saved.offsetX, 5);
  assert.equal(saved.textOffsetX, 0);
  assert.equal(saved.textOffsetY, 0);
  const savedRaw = JSON.parse(fakeStorage.getItem(TWIN_MATERIAL_STORAGE_KEY));
  assert.equal("textOffsetX" in savedRaw, false);
  assert.equal("textOffsetY" in savedRaw, false);
  assert.equal("contentOffsetX" in savedRaw, false);

  assert.doesNotMatch(twinSource, /\bnextTX\b|\bnextTY\b|\btextOffsetX\b|\btextOffsetY\b/, "DeviceTwin 不再读写材料内偏移");
});

test("C1-1：数字孪生在未连接或跨通道不匹配时不串台、不显示外设并禁用刷新与自动轮询", async () => {
  assert.equal(typeof twinMod.resolveTwinChannelSyncState, "function");

  const serialForm = {
    connection_mode: "serial",
    port: "COM3",
    baudrate: "115200",
    network_host: "192.168.1.50",
    network_telnet_port: "23",
  };
  const netStatus = {
    connected: true,
    targetKey: "network:192.168.1.50:23",
    features: { axes: ["x", "y", "z"], has_air_assist: true, speed_map: "0=0% 1000=100%" },
    liveStatus: { raw: "<Idle|MPos:42.000,18.000,0.000>" },
  };

  // 1. 跨通道不匹配：连着 Wi-Fi，当前表单选了串口 -> 不同步 features / liveStatus，禁止轮询
  const mismatch = twinMod.resolveTwinChannelSyncState(netStatus, serialForm);
  assert.equal(mismatch.channelConnected, false);
  assert.equal(mismatch.canSampleTelemetry, false);
  assert.equal(mismatch.showPeripherals, false);
  assert.equal(mismatch.liveFeatures, null);
  assert.equal(mismatch.liveStatusRaw, "");
  assert.match(mismatch.reason, /所选通道未连接/);

  // 2. 未连接 -> 同样禁止轮询、不显示外设与实时坐标
  const disconnected = twinMod.resolveTwinChannelSyncState(
    { connected: false, features: netStatus.features, liveStatus: netStatus.liveStatus },
    serialForm,
  );
  assert.equal(disconnected.channelConnected, false);
  assert.equal(disconnected.canSampleTelemetry, false);
  assert.equal(disconnected.showPeripherals, false);
  assert.equal(disconnected.liveFeatures, null);
  assert.equal(disconnected.liveStatusRaw, "");
  assert.match(disconnected.reason, /所选通道未连接/);

  // 3. 通道一致且已连接 -> 正常放行同步与采样
  const matched = twinMod.resolveTwinChannelSyncState(netStatus, {
    ...serialForm,
    connection_mode: "network",
  });
  assert.equal(matched.channelConnected, true);
  assert.equal(matched.canSampleTelemetry, true);
  assert.equal(matched.showPeripherals, true);
  assert.deepEqual(matched.liveFeatures, netStatus.features);
  assert.equal(matched.liveStatusRaw, "<Idle|MPos:42.000,18.000,0.000>");

  // 4. SSR 验证 DeviceTwin 在跨通道不匹配时不渲染外设、禁用刷新/自动刷新并提示「所选通道未连接」
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { default: DeviceTwin } = await ssrLoadModule("/src/features/twin/DeviceTwin.jsx");
    const mismatchHtml = renderToStaticMarkup(
      React.createElement(DeviceTwin, {
        onNavigate: () => {},
        connectionStatus: {
          connected: true,
          targetKey: "serial:COM9:115200",
          checkedAt: 1700000000000,
          features: { axes: ["x", "y", "z"], has_air_assist: true, speed_map: "0=0% 500=30% 1000=100%" },
          liveStatus: { raw: "<Idle|MPos:12.000,34.000,0.000>" },
        },
        setConnectionStatus: () => {},
        onOpenConnection: () => {},
      }),
    );
    assert.match(mismatchHtml, /id="twin-channel-unconnected-notice"[\s\S]*?所选通道未连接/);
    assert.match(mismatchHtml, /id="btn-twin-sample-status"[^>]*disabled/);
    assert.match(mismatchHtml, /id="btn-twin-toggle-poll"[^>]*disabled/);
    assert.doesNotMatch(mismatchHtml, /id="twin-machine-peripherals"/, "跨通道不匹配时不得展示另一通道的外设");
    assert.doesNotMatch(mismatchHtml, /Z 轴/, "跨通道不匹配时不得串用另一通道的 Z 轴");

  // 5. 源码防呆：sampleControllerStatus 发请求前必先复核 resolveTwinChannelSyncState，避免打开未连接串口触发 DTR
  const twinSource = readPageSource("features/twin/DeviceTwin.jsx");
  const sampleBlock = twinSource.slice(
    twinSource.indexOf("const sampleControllerStatus"),
    twinSource.indexOf("// 周期只读遥测采样"),
  );
  assert.match(sampleBlock, /resolveTwinChannelSyncState/);
  assert.match(sampleBlock, /if \(!sync\.canSampleTelemetry\)/);
});

test("TwinMonitor 实时报文状态与 TwinStageHud 出光功率文案（区分从未采样与曾采样后离线、功率不假设上限）", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const [{ TwinMonitor, resolveTwinTelemetryStatusView }, { TwinStageHudTop, formatTwinLaserHudLabel }] = await Promise.all([
    ssrLoadModule("/src/features/twin/TwinMonitor.jsx"),
    ssrLoadModule("/src/features/twin/TwinStageHud.jsx"),
  ]);

  // 1. 从未收到过报文：通道连着时写「尚未读取状态」，通道未连时写「所选通道未连接」，均不显示采样时间
  assert.deepEqual(
    resolveTwinTelemetryStatusView({
      channelSync: { canSampleTelemetry: true },
      effectiveTelemetry: { online: false, stateLabel: "未连接 / 无报文", tone: "neutral" },
      lastTelemetryAt: null,
    }),
    { label: "尚未读取状态", tone: "neutral", timeText: "" },
  );
  assert.deepEqual(
    resolveTwinTelemetryStatusView({
      channelSync: { canSampleTelemetry: false },
      effectiveTelemetry: { online: false, stateLabel: "未连接 / 无报文", tone: "neutral" },
      lastTelemetryAt: null,
    }),
    { label: "所选通道未连接", tone: "neutral", timeText: "" },
  );

  // 2. 在线收到报文：展示真实控制器状态与采样时间
  assert.deepEqual(
    resolveTwinTelemetryStatusView({
      channelSync: { canSampleTelemetry: true },
      effectiveTelemetry: { online: true, stateLabel: "空闲", tone: "ok" },
      lastTelemetryAt: "14:25:10",
    }),
    { label: "空闲", tone: "ok", timeText: "采样于 14:25:10" },
  );

  // 3. 曾经收到过报文、后来收不到报文或离线：不得写「尚未读取状态」，写明已收不到机器报文并保留最后采样时间
  const lostWhileConnected = resolveTwinTelemetryStatusView({
    channelSync: { canSampleTelemetry: true },
    effectiveTelemetry: { online: false, stateLabel: "未连接 / 无报文", tone: "neutral" },
    lastTelemetryAt: "14:25:10",
  });
  assert.equal(lostWhileConnected.label, "已收不到机器报文");
  assert.equal(lostWhileConnected.tone, "warn");
  assert.equal(lostWhileConnected.timeText, "最后采样于 14:25:10");

  const lostAfterDisconnect = resolveTwinTelemetryStatusView({
    channelSync: { canSampleTelemetry: false },
    effectiveTelemetry: { online: false, stateLabel: "未连接 / 无报文", tone: "neutral" },
    lastTelemetryAt: "14:25:10",
  });
  assert.equal(lostAfterDisconnect.label, "已离线 · 收不到机器报文");
  assert.equal(lostAfterDisconnect.tone, "warn");
  assert.equal(lostAfterDisconnect.timeText, "最后采样于 14:25:10");

  const monitorOfflineHtml = renderToStaticMarkup(
    React.createElement(TwinMonitor, {
      connectionView: { modeLabel: "网络", targetText: "192.0.2.10:23", targetReady: true, statusText: "未连接", statusTone: "neutral" },
      onOpenConnection: () => {},
      effectiveTelemetry: { online: false, stateLabel: "未连接 / 无报文", tone: "neutral" },
      channelSync: { channelConnected: false, canSampleTelemetry: false, reason: "所选通道未连接" },
      lastTelemetryAt: "14:25:10",
      sampleControllerStatus: () => {},
      pollingTelemetry: false,
      setPollingTelemetry: () => {},
      hasZAxis: false,
      hasBufferTelemetry: false,
      safetySwitchStatus: { state: "unknown", text: "尚未读取控制器状态" },
      peripherals: null,
    }),
  );
  assert.match(monitorOfflineHtml, /已离线 · 收不到机器报文/);
  assert.match(monitorOfflineHtml, /最后采样于 14:25:10/);
  assert.doesNotMatch(monitorOfflineHtml, /尚未读取状态/);

  // 4. TwinStageHudTop 出光功率文案：默认不假设上限，仅给可靠最大值时才附百分比
  assert.equal(formatTwinLaserHudLabel({ laserOn: false, power: 450 }), "未出光");
  assert.equal(formatTwinLaserHudLabel({ laserOn: true, power: 450 }), "出光，功率值 450");
  assert.equal(formatTwinLaserHudLabel({ laserOn: true, power: 450 }, 1000), "出光，功率值 450（45%）");
  assert.equal(formatTwinLaserHudLabel({ laserOn: true, power: 128 }, 255), "出光，功率值 128（50%）");
  const hudHtml = renderToStaticMarkup(
    React.createElement(TwinStageHudTop, {
      hudCollapsed: false,
      toggleHudCollapsed: () => {},
      isDirectHardwareCoord: false,
      pose: { laserOn: true, power: 450, feedRate: 1500 },
      readoutX: 12.5,
      readoutY: 24,
      showReadoutZ: false,
    }),
  );
  assert.match(hudHtml, /出光，功率值 450/);
});
