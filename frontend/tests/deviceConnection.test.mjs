import test from "node:test";
import assert from "node:assert/strict";
import { ssrLoadModule } from "./_viteSsr.mjs";
import {
  DRAW_CONNECTION_KEYS,
  SERIAL_BAUDRATES,
  WORKBENCH_CONNECTION_KEYS,
  checkControllerPresence,
  clearBufferedDeviceLogs,
  connectionSummaryView,
  disconnectControllerConnection,
  dualChannelCardsView,
  emitDeviceLog,
  isHostSerialAvailable,
  probeControllerConnection,
  readBufferedDeviceLogs,
  readConnectionForm,
  readRawConnection,
  readUnifiedConnection,
  readWorkbenchConnection,
  writeUnifiedConnection,
  writeWorkbenchConnection,
} from "../src/shared/device/deviceConnection.js";

function memoryStorage(initial = {}) {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => (data.has(key) ? data.get(key) : null),
    setItem: (key, value) => data.set(key, String(value)),
    removeItem: (key) => data.delete(key),
  };
}

const throwingStorage = {
  getItem() {
    throw new Error("SecurityError");
  },
  setItem() {
    throw new Error("SecurityError");
  },
};

test("工作台连接：没存过时给默认值，模式只认 serial / network", () => {
  assert.deepEqual(readWorkbenchConnection(memoryStorage()), {
    connection_mode: "network",
    network_host: "",
    network_telnet_port: "23",
    port: "",
    baudrate: "115200",
  });
  const storage = memoryStorage({
    "laser-forge-conn-mode": "serial",
    "laser-forge-serial-port": "COM3",
    "laser-forge-baud": "250000",
  });
  assert.equal(readWorkbenchConnection(storage).connection_mode, "serial");
  assert.equal(readWorkbenchConnection(storage).baudrate, "250000");
  assert.equal(readWorkbenchConnection(memoryStorage({ "laser-forge-conn-mode": "bogus" })).connection_mode, "network");
});

test("读写存储抛错时退回默认值、写入静默跳过（急停路径不能因此中断）", () => {
  assert.equal(readWorkbenchConnection(throwingStorage).connection_mode, "network");
  assert.doesNotThrow(() => writeWorkbenchConnection({ network_host: "<device-ip>" }, throwingStorage));
  assert.equal(readWorkbenchConnection(null).baudrate, "115200");
});

test("只写给出的字段，未知字段忽略，值转字符串", () => {
  const storage = memoryStorage({ "laser-forge-host": "keep" });
  writeWorkbenchConnection({ baudrate: 115200, network_telnet_port: 23, unknown: "x" }, storage);
  assert.equal(storage.data.get("laser-forge-baud"), "115200");
  assert.equal(storage.data.get("laser-forge-telnet-port"), "23");
  assert.equal(storage.data.get("laser-forge-host"), "keep");
  assert.equal(storage.data.size, 3);
});

test("原样读取区分没填与默认值；两组键互不串用", () => {
  const storage = memoryStorage({ "laserLab.network_host": "lab-host" });
  assert.deepEqual(readRawConnection(DRAW_CONNECTION_KEYS, storage), {
    connection_mode: null,
    network_host: "lab-host",
    network_telnet_port: null,
    port: null,
    baudrate: null,
  });
  assert.equal(readConnectionForm(WORKBENCH_CONNECTION_KEYS, storage).network_host, "");
  assert.equal(readConnectionForm(DRAW_CONNECTION_KEYS, storage).network_host, "lab-host");
});

test("统一连接存储与紧凑摘要：兼容旧画板回退，写入后只保留单一存储源并正确格式化状态", () => {
  const migrated = memoryStorage({
    "laser-forge-conn-mode": "network",
    "laser-forge-host": "",
    "laserLab.connection_mode": "network",
    "laserLab.network_host": "<device-ip>",
    "laserLab.network_telnet_port": "2323",
  });
  assert.deepEqual(readUnifiedConnection(migrated), {
    connection_mode: "network",
    network_host: "<device-ip>",
    network_telnet_port: "2323",
    port: "",
    baudrate: "115200",
  });

  writeUnifiedConnection({ connection_mode: "serial", port: "COM6", baudrate: 250000 }, migrated);
  assert.equal(migrated.data.has("laserLab.network_host"), false, "统一写入后应清掉旧画板连接副本");
  assert.equal(readUnifiedConnection(migrated).connection_mode, "serial");
  assert.equal(readUnifiedConnection(migrated).port, "COM6");
  assert.doesNotThrow(() => writeUnifiedConnection({ network_host: "<device-ip>" }, throwingStorage));

  assert.deepEqual(connectionSummaryView({ connection_mode: "network", network_host: "" }, null), {
    modeLabel: "网络",
    targetReady: false,
    targetText: "未填 IP",
    statusText: "未连接",
    statusTone: "off",
  });
  assert.deepEqual(
    connectionSummaryView(
      { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" },
      { connected: true, checkedAt: 1000, summary: "Idle" },
    ),
    {
      modeLabel: "网络",
      targetReady: true,
      targetText: "<device-ip>:23",
      statusText: "已连接",
      statusTone: "ok",
    },
  );
  assert.deepEqual(
    connectionSummaryView(
      { connection_mode: "serial", port: "COM3", baudrate: "115200" },
      { connected: false, checkedAt: 1000, summary: "打开串口失败" },
    ),
    {
      modeLabel: "串口",
      targetReady: true,
      targetText: "COM3 · 115200",
      statusText: "打开串口失败",
      statusTone: "bad",
    },
  );
});

test("旧数据迁移：旧工作台只有残留默认串口、画板 laserLab.* 存了 network IP 时，统一读出 network + 该 IP 且写回后不丢", () => {
  const legacy = memoryStorage({
    // 旧工作台启动枚举时自动落下的默认串口，connection_mode 与 host 均未设置
    "laser-forge-serial-port": "/dev/cu.Bluetooth-Incoming-Port",
    // 用户此前在创作画板配好的真实网络控制器
    "laserLab.connection_mode": "network",
    "laserLab.network_host": "<device-ip>",
    "laserLab.network_telnet_port": "2323",
  });

  const unified = readUnifiedConnection(legacy);
  assert.equal(unified.connection_mode, "network", "残留串口不得在无模式下遮蔽画板已配好的网络模式");
  assert.equal(unified.network_host, "<device-ip>", "必须读出画板保存的控制器 IP");
  assert.equal(unified.network_telnet_port, "2323");

  // 部分字段写回（如仅改端口或波特率）后，旧画板键被清理，但迁移出的 network_host 必须已完整落入新存储源且不丢失
  writeUnifiedConnection({ network_telnet_port: "23" }, legacy);
  assert.equal(legacy.data.has("laserLab.network_host"), false, "写回后清理旧 laserLab 副本");
  const afterPartialWrite = readUnifiedConnection(legacy);
  assert.equal(afterPartialWrite.connection_mode, "network");
  assert.equal(afterPartialWrite.network_host, "<device-ip>", "部分写回后原画板控制器 IP 不得丢失");
  assert.equal(afterPartialWrite.network_telnet_port, "23");
});

test("共享波特率常量、统一握手探测提示文案与终端日志缓冲", async () => {
  assert.deepEqual(
    SERIAL_BAUDRATES,
    [9600, 19200, 38400, 57600, 115200, 230400, 250000, 460800, 921600],
    "全站共享单一波特率列表且包含 19200 与 38400",
  );

  const okProbe = await probeControllerConnection(
    async (_url, payload) => {
      assert.deepEqual(payload, {
        connection_mode: "network",
        network_host: "<device-ip>",
        network_telnet_port: 23,
      });
      return {
        ok: true,
        data: {
          success: true,
          result: { network_connected: true, summary: "FluidNC Idle ($32=1)", machine_limits: { x_accel_mm_s2: 1200 } },
        },
      };
    },
    { connection_mode: "network", network_host: " <device-ip> ", network_telnet_port: "23" },
    12345,
  );
  assert.equal(okProbe.connected, true);
  assert.equal(okProbe.status.checkedAt, 12345);
  assert.match(okProbe.text, /语音和 AI 发送时没指定串口或 IP 就用这个连接/);
  assert.deepEqual(okProbe.machineLimits, { x_accel_mm_s2: 1200 });

  const failProbe = await probeControllerConnection(
    async () => ({ ok: false, data: { success: false, result: "连接被拒绝" } }),
    { connection_mode: "serial", port: "COM5", baudrate: 38400 },
    67890,
  );
  assert.equal(failProbe.connected, false);
  assert.equal(failProbe.status.checkedAt, 67890);
  assert.equal(failProbe.text, "连接被拒绝");

  clearBufferedDeviceLogs();
  emitDeviceLog("DEVICE", "握手探测通过", "ok");
  const logs = readBufferedDeviceLogs();
  assert.equal(logs.length, 1);
  assert.equal(logs[0].tag, "DEVICE");
  assert.equal(logs[0].level, "ok");
  clearBufferedDeviceLogs();
});

test("串口可用性按后端宿主判定：仅 Tauri 安卓本地宿主隐藏串口，安卓浏览器访问电脑端保留串口", async () => {
  const { isTauriHost } = await import("../src/shared/api/authSession.js");
  const androidNav = {
    userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/126.0.0.0 Mobile Safari/537.36",
    platform: "Linux armv81",
  };
  const macNav = {
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)",
    platform: "MacIntel",
  };

  // 1. 安卓手机浏览器通过 http://<device-ip>:<port> 访问电脑端：宿主是电脑，必须保留串口
  const androidBrowserWin = { location: { protocol: "http:", hostname: "192.0.2.10", port: "9666" } };
  assert.equal(isTauriHost(androidBrowserWin), false);
  assert.equal(isHostSerialAvailable({ win: androidBrowserWin, nav: androidNav, remote: false }), true);

  // 2. Tauri 安卓 App 本机模式（非连接电脑模式）：本机无 USB 串口后端，隐藏串口
  const tauriAndroidWin = {
    __TAURI__: { core: { invoke: () => {} } },
    location: { protocol: "http:", hostname: "tauri.localhost" },
  };
  assert.equal(isTauriHost(tauriAndroidWin), true);
  assert.equal(isHostSerialAvailable({ win: tauriAndroidWin, nav: androidNav, remote: false }), false);

  // 3. Tauri 安卓 App 开启“连接电脑 MOSS”远程模式：后端在电脑上，保留串口
  assert.equal(isHostSerialAvailable({ win: tauriAndroidWin, nav: androidNav, remote: true }), true);

  // 4. 电脑 Tauri 桌面端：保留串口
  const tauriDesktopWin = {
    __TAURI__: { core: { invoke: () => {} } },
    location: { protocol: "tauri:", hostname: "localhost" },
  };
  assert.equal(isTauriHost(tauriDesktopWin), true);
  assert.equal(isHostSerialAvailable({ win: tauriDesktopWin, nav: macNav, remote: false }), true);
});

test("雕刻机有效行程按连接目标分桶保存：localStorage 仅存硬件缓存、后端手填优先于固件、再次握手不丢后端手填与 16 目标淘汰", async () => {
  const {
    WORKSPACE_LIMITS_KEY,
    connectionTargetKey,
    formatWorkspaceLimitsLabel,
    overlayBackendManualTravel,
    readRawLocalWorkspaceLimitsStore,
    readWorkspaceLimitsStore,
    registerBackendWorkspaceManualReader,
    resolveWorkspaceLimitsForTarget,
    syncHardwareWorkspaceLimits,
    workspaceLimitsExceedsHardwareWarning,
  } = await import("../src/shared/device/deviceConnection.js");
  const store = memoryStorage();
  const targetA = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };
  const targetB = { connection_mode: "serial", port: "COM3", baudrate: "115200" };
  const keyA = connectionTargetKey(targetA);

  assert.equal(keyA, "network:192.0.2.10:23");
  assert.equal(connectionTargetKey(targetB), "serial:COM3:115200");
  assert.deepEqual(readWorkspaceLimitsStore(store), { targets: {} });
  const initialA = resolveWorkspaceLimitsForTarget(store, targetA);
  assert.equal(initialA.x_travel_mm, 100);
  assert.equal(initialA.y_travel_mm, 100);
  assert.deepEqual(initialA.sources, { x: "default", y: "default", z: "default" });
  assert.equal(formatWorkspaceLimitsLabel(initialA), "默认 100");

  // 1. 固件上报 300×200，targetA 用固件值且 localStorage 不含 manual 键，targetB 仍默认 100
  const hwA = syncHardwareWorkspaceLimits({ x_travel_mm: 300, y_travel_mm: 200 }, targetA, store);
  assert.equal(hwA.x_travel_mm, 300);
  assert.equal(hwA.y_travel_mm, 200);
  assert.deepEqual(hwA.sources, { x: "hardware", y: "hardware", z: "default" });
  assert.equal(formatWorkspaceLimitsLabel(hwA), "固件 300×200");
  assert.equal(workspaceLimitsExceedsHardwareWarning(hwA), "");
  assert.equal("manual" in JSON.parse(store.getItem(WORKSPACE_LIMITS_KEY)).targets[keyA], false);
  assert.equal(resolveWorkspaceLimitsForTarget(store, targetB).x_travel_mm, 100);

  // 2. localStorage 里即使残留旧版 manual 字段，硬件缓存读入口也忽略它（旧手填由 r78 一次性迁移到后端）
  const withLegacyManual = JSON.parse(store.getItem(WORKSPACE_LIMITS_KEY));
  withLegacyManual.targets[keyA].manual = { x: 400, y: 300 };
  store.setItem(WORKSPACE_LIMITS_KEY, JSON.stringify(withLegacyManual));
  assert.equal(readRawLocalWorkspaceLimitsStore(store).targets[keyA].manual, undefined);
  assert.equal(resolveWorkspaceLimitsForTarget(store, targetA).x_travel_mm, 300);

  // 3. 后端档案叠加手填行程 400×300：手填优先于固件，且提示大于固件行程
  const backendProfiles = {
    targets: {
      [keyA]: { manual_travel: { x_travel_mm: 400, y_travel_mm: 300 }, updated_at: 20 },
    },
  };
  const mergedA = overlayBackendManualTravel(readRawLocalWorkspaceLimitsStore(store), backendProfiles);
  const manA = resolveWorkspaceLimitsForTarget(mergedA, targetA);
  assert.equal(manA.x_travel_mm, 400);
  assert.equal(manA.y_travel_mm, 300);
  assert.deepEqual(manA.sources, { x: "manual", y: "manual", z: "default" });
  assert.equal(manA.has_manual, true);
  assert.equal(formatWorkspaceLimitsLabel(manA), "手填 400×300");
  assert.equal(
    workspaceLimitsExceedsHardwareWarning(manA),
    "大于固件报告的 300×200 mm，发送时仍按固件行程拦截",
  );

  // 4. 默认存储下再次握手（固件改为 320×200）：localStorage 只写 hardware（不写 manual），返回值保留后端手填 400×300
  const prevLocalStorage = globalThis.localStorage;
  try {
    globalThis.localStorage = store;
    registerBackendWorkspaceManualReader(() => backendProfiles);
    const reProbedA = syncHardwareWorkspaceLimits({ x_travel_mm: 320, y_travel_mm: 200 }, targetA);
    assert.equal(reProbedA.x_travel_mm, 400);
    assert.equal(reProbedA.y_travel_mm, 300);
    assert.deepEqual(reProbedA.hardware, { x: 320, y: 200, z: null });
    assert.equal(
      workspaceLimitsExceedsHardwareWarning(reProbedA),
      "大于固件报告的 320×200 mm，发送时仍按固件行程拦截",
    );
    const persistedAfterProbe = JSON.parse(store.getItem(WORKSPACE_LIMITS_KEY));
    assert.deepEqual(persistedAfterProbe.targets[keyA].hardware, { x: 320, y: 200 });
    // 未完成 r78 迁移前保留原 JSON 里的旧 manual，防止被握手提前抹掉；读入口仍不暴露它
    assert.deepEqual(persistedAfterProbe.targets[keyA].manual, { x: 400, y: 300 });
    assert.equal(readRawLocalWorkspaceLimitsStore(store).targets[keyA].manual, undefined);
  } finally {
    registerBackendWorkspaceManualReader(null);
    if (prevLocalStorage === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prevLocalStorage;
  }

  // 5. 在 targetB 握手单轴（仅 X=260）：targetB 的 Y 回退默认 100，不影响 targetA 的硬件记录
  const singleB = syncHardwareWorkspaceLimits({ x_travel_mm: 260 }, targetB, store);
  assert.equal(singleB.x_travel_mm, 260);
  assert.equal(singleB.y_travel_mm, 100);
  assert.deepEqual(singleB.sources, { x: "hardware", y: "default", z: "default" });
  assert.equal(resolveWorkspaceLimitsForTarget(store, targetA).x_travel_mm, 320);

  // 6. 握手未报任何行程时清空该目标 hardware，回退默认 100
  const clearedB = syncHardwareWorkspaceLimits({ x_accel_mm_s2: 1200 }, targetB, store);
  assert.equal(clearedB.x_travel_mm, 100);
  assert.equal(clearedB.y_travel_mm, 100);
  assert.deepEqual(clearedB.sources, { x: "default", y: "default", z: "default" });

  // 7. 兼容旧单条记录：带 target_key 且来自固件的迁移到 hardware，无 target_key 或旧手填单条不进硬件缓存
  const legacyWithKey = memoryStorage();
  legacyWithKey.setItem(
    WORKSPACE_LIMITS_KEY,
    JSON.stringify({ x_travel_mm: 220, y_travel_mm: 180, from_hardware: true, target_key: "serial:com3:115200" }),
  );
  assert.equal(resolveWorkspaceLimitsForTarget(legacyWithKey, targetB).x_travel_mm, 220);
  assert.equal(resolveWorkspaceLimitsForTarget(legacyWithKey, targetA).x_travel_mm, 100);

  const legacyWithoutKey = memoryStorage();
  legacyWithoutKey.setItem(
    WORKSPACE_LIMITS_KEY,
    JSON.stringify({ x_travel_mm: 220, y_travel_mm: 180, from_hardware: true }),
  );
  assert.equal(resolveWorkspaceLimitsForTarget(legacyWithoutKey, targetB).x_travel_mm, 100);

  const legacyManualSingle = memoryStorage();
  legacyManualSingle.setItem(
    WORKSPACE_LIMITS_KEY,
    JSON.stringify({ x_travel_mm: 260, y_travel_mm: 190, manual: true, target_key: "serial:COM3:115200" }),
  );
  assert.deepEqual(readRawLocalWorkspaceLimitsStore(legacyManualSingle), { targets: {} });

  // 8. 最多保留 16 个目标，超出时淘汰最旧的
  const capStore = memoryStorage();
  for (let i = 1; i <= 18; i += 1) {
    syncHardwareWorkspaceLimits(
      { x_travel_mm: 100 + i, y_travel_mm: 100 + i },
      `network:192.0.2.${i}:23`,
      capStore,
    );
  }
  const savedKeys = Object.keys(readWorkspaceLimitsStore(capStore).targets);
  assert.equal(savedKeys.length, 16);
  assert.equal(savedKeys.includes("network:192.0.2.1:23"), false, "最旧目标 #1 应被淘汰");
  assert.equal(savedKeys.includes("network:192.0.2.2:23"), false, "最旧目标 #2 应被淘汰");
  assert.equal(savedKeys.includes("network:192.0.2.18:23"), true);
});

test("r68 硬件证据链：同地址换机重置行程与运动参数、软限位风险提示与超速警告展示", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const {
    WORKSPACE_LIMITS_KEY,
    connectionTargetKey,
    formatDeviceIdentity,
    probeControllerConnection,
    readWorkspaceLimitsStore,
    registerBackendWorkspaceManualReader,
    resolveSoftLimitSendWarning,
    resolveWorkspaceLimitsForTarget,
    syncHardwareWorkspaceLimits,
  } = await import("../src/shared/device/deviceConnection.js");
  const { readMachineMotion, writeMachineMotion } = await import("../src/shared/materials/fillOptions.js");
  const { aiPreviewNotes } = await import("../src/shared/job/aiPreviewState.js");
  const { summaryDisplayWarnings } = await import("../src/shared/engrave/jobSummaryView.js");

  const store = memoryStorage();
  const target = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };
  const targetKey = connectionTargetKey(target);
  const prevLocalStorage = globalThis.localStorage;

  try {
    globalThis.localStorage = store;
    // 1) 未握手时软限位风险未知、尚不误报“固件未报告行程”
    assert.equal(resolveSoftLimitSendWarning(target, store), "");

    // 2) 机器 A 握手：上报 300×200、FluidNC v3.7.8 (Laser-A)、加速度 1500，同时后端已有手填 400×300
    registerBackendWorkspaceManualReader(() => ({
      targets: {
        [targetKey]: { manual_travel: { x_travel_mm: 400, y_travel_mm: 300 }, updated_at: 10 },
      },
    }));
    syncHardwareWorkspaceLimits(
      { x_travel_mm: 300, y_travel_mm: 200, x_accel_mm_s2: 1500 },
      target,
      undefined,
      {
        probed: true,
        identity: { firmware: "FluidNC", version: "v3.7.8", machine_name: "Laser-A" },
        softLimitsEnabled: true,
        homingEnabled: true,
      },
    );
    writeMachineMotion({ x_accel_mm_s2: 1500, x_max_rate_mm_per_min: 6000 }, target, store);
    assert.equal("manual" in JSON.parse(store.getItem(WORKSPACE_LIMITS_KEY)).targets[targetKey], false);
    assert.equal(resolveWorkspaceLimitsForTarget(readWorkspaceLimitsStore(), target).x_travel_mm, 400);
    assert.deepEqual(readMachineMotion(target, store), { x_accel_mm_s2: 1500, x_max_rate_mm_per_min: 6000 });
    assert.equal(resolveSoftLimitSendWarning(target, store), "", "固件已上报双轴行程时不提示软限位缺失");

    // 3) 同一机器再次握手（identity 一致），保留后端手填 400×300 与运动参数，不报换机
    const sameMachine = syncHardwareWorkspaceLimits(
      { x_travel_mm: 300, y_travel_mm: 200 },
      target,
      undefined,
      {
        probed: true,
        identity: { firmware: "FluidNC", version: "v3.7.8", machine_name: "Laser-A" },
        softLimitsEnabled: true,
        homingEnabled: true,
      },
    );
    assert.equal(sameMachine.identity_changed_notice, "");
    assert.equal(sameMachine.x_travel_mm, 400);
    assert.deepEqual(readMachineMotion(target, store), { x_accel_mm_s2: 1500, x_max_rate_mm_per_min: 6000 });

    // 4) 新握手未返回 identity（null）时不误判换机，保留后端手填值
    const missingIdentity = syncHardwareWorkspaceLimits(
      { x_travel_mm: 300, y_travel_mm: 200 },
      target,
      undefined,
      { probed: true, identity: null, softLimitsEnabled: true, homingEnabled: true },
    );
    assert.equal(missingIdentity.identity_changed_notice, "");
    assert.equal(missingIdentity.x_travel_mm, 400);

    // 5) 同一地址换成机器 B（Grbl 1.1h.20190825，未上报行程且 $20=0 软限位未开启）：
    //    清空旧固件值与运动参数、跳过旧后端手填叠加、回退默认 100×100，并返回换机提示与软限位风险提示
    assert.equal(
      formatDeviceIdentity({ firmware: "FluidNC", version: "v3.7.8", machine_name: "Laser-A" }),
      "FluidNC v3.7.8 (Laser-A)",
    );
    const swapped = syncHardwareWorkspaceLimits(
      null,
      target,
      undefined,
      {
        probed: true,
        identity: { firmware: "Grbl", version: "1.1h.20190825", machine_name: null },
        softLimitsEnabled: false,
        homingEnabled: false,
      },
    );
    assert.equal(
      swapped.identity_changed_notice,
      "检测到 192.0.2.10:23 上的机器已更换（原 FluidNC v3.7.8 (Laser-A) → 新 Grbl 1.1h.20190825），已重置行程与运动参数",
    );
    assert.equal(swapped.x_travel_mm, 100);
    assert.equal(swapped.y_travel_mm, 100);
    assert.equal(swapped.has_manual, false);
    assert.equal(readMachineMotion(target, store), null, "换机后应清空按目标保存的旧机器运动参数");
    assert.equal(
      resolveSoftLimitSendWarning(target, store),
      "固件未报告行程且软限位未开启，越界不会被拦截",
    );

    // 软限位未知时返回对应提示；软限位开启时不提示
    syncHardwareWorkspaceLimits(null, target, store, {
      probed: true,
      identity: { firmware: "Grbl", version: "1.1h.20190825" },
      softLimitsEnabled: null,
      homingEnabled: null,
    });
    assert.equal(
      resolveSoftLimitSendWarning(target, store),
      "固件未报告行程且软限位状态未知，越界可能不会被拦截",
    );
    syncHardwareWorkspaceLimits(null, target, store, {
      probed: true,
      identity: { firmware: "Grbl", version: "1.1h.20190825" },
      softLimitsEnabled: true,
      homingEnabled: false,
    });
    assert.equal(resolveSoftLimitSendWarning(target, store), "");

    // 6) probeControllerConnection 透传 identity、softLimitsEnabled、homingEnabled 且不往 machineLimits 挂隐藏 Symbol
    const probeOut = await probeControllerConnection(
      async () => ({
        ok: true,
        data: {
          success: true,
          result: {
            network_connected: true,
            summary: "Grbl Ready",
            soft_limits_enabled: false,
            homing_enabled: true,
            identity: { firmware: "Grbl", version: "1.1h", machine_name: null },
            machine_limits: { x_travel_mm: 250 },
          },
        },
      }),
      target,
      999,
    );
    assert.equal(probeOut.softLimitsEnabled, false);
    assert.equal(probeOut.homingEnabled, true);
    assert.deepEqual(probeOut.identity, { firmware: "Grbl", version: "1.1h" });
    assert.deepEqual(Object.getOwnPropertySymbols(probeOut.machineLimits), []);
  } finally {
    registerBackendWorkspaceManualReader(null);
    if (prevLocalStorage === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prevLocalStorage;
  }

  // 7) 发送确认框与预览摘要同时展示软限位提示与超速警告
  const speedWarn = "雕刻速度 4500 mm/min 超过固件最大速度 3000 mm/min，固件会自动降速，工时与出光效果会偏离设定";
  const summary = {
    material: "椴木",
    thickness_mm: 3,
    actual_width_mm: 40,
    actual_height_mm: 20,
    power: 400,
    speed: 4500,
    passes: 1,
    estimated_display: "12.0 秒",
    can_send: true,
    mode: "vector",
    task_type: "engrave",
    warnings: [speedWarn],
  };
  assert.deepEqual(summaryDisplayWarnings(summary), [speedWarn]);
  assert.ok(aiPreviewNotes({ artifacts: { warnings: [speedWarn] } }).includes(speedWarn));

  const { SendConfirmDialog } = await ssrLoadModule("/src/features/draw/SendConfirmDialog.jsx");
  const html = renderToStaticMarkup(
    React.createElement(SendConfirmDialog, {
      summary,
      target: "192.0.2.10:23",
      sendAllowed: true,
      safetyWarning: "固件未报告行程且软限位未开启，越界不会被拦截",
      onCancel: () => {},
      onConfirm: () => {},
    }),
  );
  assert.match(html, /id="draw-confirm-warning"/);
  assert.match(html, /固件未报告行程且软限位未开启，越界不会被拦截/);
  assert.match(html, /超过固件最大速度 3000 mm\/min/);
});

test("双通道并列视图（串口优先 + 单活连接标记）、主动断开与在线巡检", async () => {
  const form = {
    connection_mode: "network",
    port: "COM6",
    baudrate: "115200",
    network_host: "<device-ip>",
    network_telnet_port: "23",
  };
  const cards = dualChannelCardsView(form, {
    connected: true,
    mode: "network",
    targetKey: "network:<device-ip>:23",
  });
  assert.equal(cards.length, 2);
  assert.equal(cards[0].mode, "serial", "USB 串口始终排在第一顺位优先推荐");
  assert.equal(cards[0].badge, "优先推荐");
  assert.equal(cards[0].targetText, "COM6 · 115200", "切换到网络模式时仍同时显示已保存的串口配置");
  assert.equal(cards[0].selected, false);
  assert.equal(cards[0].connected, false);
  assert.equal(cards[1].mode, "network");
  assert.equal(cards[1].targetText, "<device-ip>:23");
  assert.equal(cards[1].selected, true);
  assert.equal(cards[1].connected, true, "只有当前真正连上的那条链路标为已连接");

  const mobileCards = dualChannelCardsView(form, null, { serialAvailable: false });
  assert.deepEqual(mobileCards.map((c) => c.mode), ["network"]);

  const busyDisc = await disconnectControllerConnection(async () => ({
    ok: false,
    status: 409,
    data: { success: false, result: "正在加工中", detail: { error_code: "device_busy" } },
  }));
  assert.equal(busyDisc.ok, false);
  assert.equal(busyDisc.busy, true);
  assert.equal(busyDisc.message, "正在加工中");

  const okDisc = await disconnectControllerConnection(async () => ({
    ok: true,
    data: { success: true, result: { connected: false } },
  }));
  assert.equal(okDisc.ok, true);
  assert.equal(okDisc.status.connected, false);

  const lostPres = await checkControllerPresence(async () => ({
    ok: true,
    data: {
      success: true,
      result: { connected: false, lost: true, busy: false, summary: "USB 串口已拔出" },
    },
  }));
  assert.equal(lostPres.ok, true);
  assert.equal(lostPres.lost, true);
  assert.equal(lostPres.summary, "USB 串口已拔出");

  const busyUnknownPres = await checkControllerPresence(async () => ({
    ok: true,
    data: {
      success: true,
      result: { connected: null, lost: false, busy: true, target_key: "network:<device-ip>:23" },
    },
  }));
  assert.equal(busyUnknownPres.ok, true);
  assert.equal(busyUnknownPres.connected, null, "任务忙碌期间 connected=null 应原样保留为未知态而非转成 false");
  assert.equal(busyUnknownPres.busy, true);

  const {
    backendTargetMatchesLocal,
    connectionSummaryView,
    shouldAutoDisconnectOnFormChange,
  } = await import("../src/shared/device/deviceConnection.js");
  assert.equal(
    backendTargetMatchesLocal("serial:COM9:115200", "serial::115200", { allowEmptyLocalTarget: true }),
    true,
    "掉线归属：前端空串口自动选首个端口时应匹配后端枚举出的同波特率串口",
  );
  assert.equal(
    backendTargetMatchesLocal("serial:COM9:115200", "serial::115200", { allowEmptyLocalTarget: false }),
    false,
    "正向同步在线态：前端未配置端口时不得凭空匹配任意已连串口",
  );
  assert.equal(
    backendTargetMatchesLocal("serial:COM10:115200", "serial:\\\\.\\com10:115200"),
    true,
    "Windows 串口大小写与 \\\\.\\ 前缀规范化后应一致匹配",
  );
  assert.equal(
    backendTargetMatchesLocal("network:fluidnc.local:23", "network:FluidNC.local:23"),
    true,
    "网络主机名忽略大小写匹配",
  );
  assert.equal(
    backendTargetMatchesLocal("network:[fe80::1]:23", "network:[FE80::1]:23"),
    true,
    "IPv6 单层方括号与大小写规范化后一致匹配",
  );
  assert.equal(
    backendTargetMatchesLocal("serial:COM9:115200", "serial:COM8:115200", { allowEmptyLocalTarget: true }),
    false,
    "用户已切换到其他串口号时不得误匹配旧目标掉线",
  );
  assert.equal(
    connectionSummaryView(form, { connected: null, checkedAt: 1700000000000 }).statusText,
    "状态未知",
  );
  assert.equal(
    shouldAutoDisconnectOnFormChange({ wasConnected: true, desktopMain: true, readOnlyClient: false }),
    true,
    "桌面主窗口改连接表单时应发断开请求",
  );
  assert.equal(
    shouldAutoDisconnectOnFormChange({
      wasConnected: true,
      desktopMain: false,
      readOnlyClient: true,
      sessionOwnedConnection: true,
    }),
    false,
    "手机远程或局域网只读客户端改本地表单绝不能清掉桌面已连接状态",
  );
  assert.equal(
    shouldAutoDisconnectOnFormChange({
      wasConnected: true,
      desktopMain: false,
      readOnlyClient: false,
      sessionOwnedConnection: false,
    }),
    false,
    "非连接所有者的旁路会话改表单不发断开",
  );
  assert.equal(
    shouldAutoDisconnectOnFormChange({
      wasConnected: true,
      desktopMain: false,
      readOnlyClient: false,
      sessionOwnedConnection: true,
    }),
    true,
    "独立本机工作台会话主动建立连接后改表单可断开自身连接",
  );

  // 握手完成时刻 checkedAt 必须在异步请求返回后采集，严格晚于发起时刻且不早于请求在途时刻，防止在途 /api/system/info 轮询竞态误清连接
  const startedAt = Date.now();
  const delayedProbe = await (async () => {
    let mid = 0;
    const out = await probeControllerConnection(async () => {
      await new Promise((r) => setTimeout(r, 12));
      mid = Date.now();
      await new Promise((r) => setTimeout(r, 12));
      return {
        ok: true,
        data: { success: true, result: { network_connected: true, summary: "Idle" } },
      };
    }, form);
    assert.ok(
      mid > startedAt,
      `在途时刻 (${mid}) 须严格晚于握手发起时刻 (${startedAt})`,
    );
    assert.ok(
      out.status.checkedAt > startedAt && out.status.checkedAt >= mid,
      `checkedAt (${out.status.checkedAt}) 须在握手返回后采集，不得早于在途时刻 (${mid})`,
    );
    return out;
  })();
  assert.equal(delayedProbe.connected, true);
  assert.equal(delayedProbe.status.ownedBySession, true);

  // 多设备忙碌期柔和接入（deferred_handshake）与第 6 台连接上限（controller_connection_limit）透传
  const deferredOut = await probeControllerConnection(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          network_connected: true,
          connected: true,
          deferred_handshake: true,
          summary: "网络 已接入 (<device-ip>:23)，激光机正在加工，已开启实时状态同步",
          live_status: {
            state: "Run",
            activity: "busy",
            busy: true,
            non_idle: true,
            local_active: false,
            label_zh: "正在加工",
            mpos: [12, 8, 0],
            feed_rate: 1200,
            spindle_speed: 600,
          },
        },
      },
    }),
    form,
    1700000005000,
  );
  assert.equal(deferredOut.connected, true);
  assert.equal(deferredOut.deferredHandshake, true);
  assert.equal(deferredOut.status.liveStatus.state, "Run");
  assert.equal(connectionSummaryView(form, deferredOut.status).statusText, "正在加工");

  const limitOut = await probeControllerConnection(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          network_connected: false,
          connected: false,
          error_code: "controller_connection_limit",
          summary: "控制器连接数已满（FluidNC Wi-Fi 最多同时连接 4 台设备，外加 1 台 USB 串口），请先断开其他闲置设备后再试",
        },
      },
    }),
    form,
    1700000006000,
  );
  assert.equal(limitOut.connected, false);
  assert.equal(limitOut.errorCode, "controller_connection_limit");
  assert.match(limitOut.text, /控制器连接数已满/);
});

test("切换通道卡只是查看动作：已连接通道自身的目标没变就不清状态、不断开", async () => {
  const { channelTargetKeys, connectedChannelTargetChanged } = await import("../src/shared/device/deviceConnection.js");
  const keys = (over) => channelTargetKeys({
    mode: "serial",
    serialPort: "COM3",
    baudrate: 115200,
    networkHost: "<device-ip>",
    telnetPort: 23,
    ...over,
  });
  const serialMode = keys({});
  const networkMode = keys({ mode: "network" });
  assert.equal(serialMode.serialKey, "serial:COM3:115200");
  assert.equal(serialMode.networkKey, "network:<device-ip>:23");
  assert.equal(keys({ networkHost: "  <device-ip> " }).networkKey, serialMode.networkKey, "主机首尾空白不算变化");

  // 串口已连接，点 Wi-Fi 通道卡：只改 mode
  assert.equal(
    connectedChannelTargetChanged({ prev: serialMode, next: networkMode, statusTargetKey: "serial:COM3:115200" }),
    false,
  );
  // 反过来：Wi-Fi 已连接，点串口卡
  assert.equal(
    connectedChannelTargetChanged({ prev: networkMode, next: serialMode, statusTargetKey: "network:<device-ip>:23" }),
    false,
  );
  // 串口已连接时在另一通道（Wi-Fi）改主机，不影响已连接通道
  assert.equal(
    connectedChannelTargetChanged({
      prev: networkMode,
      next: keys({ mode: "network", networkHost: "<other-ip>" }),
      statusTargetKey: "serial:COM3:115200",
    }),
    false,
  );
  // 改了已连接通道自己的串口 / 波特率 / 主机 / 端口才算变化
  assert.equal(
    connectedChannelTargetChanged({ prev: serialMode, next: keys({ serialPort: "COM4" }), statusTargetKey: "serial:COM3:115200" }),
    true,
  );
  assert.equal(
    connectedChannelTargetChanged({ prev: serialMode, next: keys({ baudrate: 250000 }), statusTargetKey: "serial:COM3:115200" }),
    true,
  );
  assert.equal(
    connectedChannelTargetChanged({
      prev: networkMode,
      next: keys({ mode: "network", telnetPort: 2323 }),
      statusTargetKey: "network:<device-ip>:23",
    }),
    true,
  );
  // 状态没带 targetKey 时按变化前的模式判定
  assert.equal(connectedChannelTargetChanged({ prev: serialMode, next: networkMode, statusTargetKey: "" }), false);
  assert.equal(
    connectedChannelTargetChanged({ prev: serialMode, next: keys({ serialPort: "COM4", mode: "network" }), statusTargetKey: "" }),
    true,
  );
});

test("只点另一张通道卡：连接摘要如实显示后端仍连着的原通道，工作台不再自行把状态置成未连接，开刻 / 续雕前拦截所选通道", async () => {
  const { connectedTargetMismatch, describeConnectedTargetKey } = await import("../src/shared/device/deviceConnection.js");
  const { readPageSource } = await import("./pageSource.mjs");
  const serialStatus = { connected: true, checkedAt: 1000, targetKey: "serial:COM3:115200", summary: "Idle" };
  const networkForm = { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" };
  const serialForm = { connection_mode: "serial", port: "COM3", baudrate: "115200", network_host: "<device-ip>" };

  assert.equal(connectedTargetMismatch(serialStatus, networkForm), "serial:COM3:115200");
  assert.equal(connectedTargetMismatch(serialStatus, serialForm), "");
  assert.equal(connectedTargetMismatch({ ...serialStatus, connected: false }, networkForm), "");
  assert.equal(connectedTargetMismatch({ connected: true, checkedAt: 1 }, networkForm), "", "状态缺 targetKey 按同一目标处理");
  assert.equal(
    connectedTargetMismatch({ connected: true, targetKey: "network:<DEVICE-IP>:23" }, networkForm),
    "",
    "主机大小写按后端同口径比较",
  );
  assert.equal(
    connectedTargetMismatch(serialStatus, { connection_mode: "network", network_host: "" }),
    "serial:COM3:115200",
    "所选通道没填地址时也如实指出已连的是另一通道",
  );
  assert.deepEqual(describeConnectedTargetKey("serial:COM3:115200"), { modeLabel: "串口", targetText: "COM3 · 115200" });
  assert.deepEqual(describeConnectedTargetKey("network:<device-ip>:23"), { modeLabel: "网络", targetText: "<device-ip>:23" });

  // 串口已连、表单切到网络卡：摘要显示所选网络通道但标“未连接”并注明实际连着的串口，而不是“网络 <device-ip>:23 · 已连接”
  assert.deepEqual(connectionSummaryView(networkForm, serialStatus), {
    modeLabel: "网络",
    targetReady: true,
    targetText: `${networkForm.network_host}:23`,
    statusText: "未连接（当前连着串口 COM3 · 115200）",
    statusTone: "warn",
  });
  assert.deepEqual(connectionSummaryView(serialForm, serialStatus), {
    modeLabel: "串口",
    targetReady: true,
    targetText: "COM3 · 115200",
    statusText: "已连接",
    statusTone: "ok",
  });

  const home = readPageSource("engrave/useEngraveSession.js");
  const sendHook = [
    readPageSource("engrave/useEngraveSend.js"),
    readPageSource("engrave/engraveSendResume.js"),
  ].join("\n");
  const framingHook = readPageSource("engrave/useEngraveFraming.js");
  assert.doesNotMatch(home, /连接参数已更改，请点击「连接」重新连接设备/, "工作台不得绕过 main.jsx 的通道判断自行清掉连接状态");
  assert.match(home, /useEngraveSend\(/, "创作会话开刻与续雕委托给 useEngraveSend");
  assert.match(home, /useEngraveFraming\(/, "创作会话走边框委托给 useEngraveFraming");
  const gates = sendHook.match(/blockIfConnectedElsewhere\("(?:发送失败|无法接着刻) · 所选通道未连接"\)/g) || [];
  assert.equal(gates.length, 6, "开刻与续雕在确认前、确认后、自动握手后各拦一次");
  const sendGate = sendHook.indexOf('if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {');
  const sendConnected = sendHook.indexOf("let isConnected = connectionStatusRef?.current?.connected;");
  assert.ok(sendGate > 0 && sendGate < sendConnected, "确认后的拦截要在复用“已连接”跳过握手之前");

  // 走边框同样会驱动机器：确认前、确认后各拦一次（2026-12-11）
  const frameGates = framingHook.match(/blockIfConnectedElsewhere\("走边框失败 · 所选通道未连接", "走边框"\)/g) || [];
  assert.equal(frameGates.length, 2, "走边框在确认前、确认后各拦一次");
  const frameStart = framingHook.indexOf("const framingFlow = useCallback(async () => {");
  const framePost = framingHook.indexOf('postJsonFn("/api/device/framing"', frameStart);
  const lastFrameGate = framingHook.lastIndexOf('blockIfConnectedElsewhere("走边框失败', framePost);
  assert.ok(frameStart > 0 && lastFrameGate > frameStart && lastFrameGate < framePost, "走边框的拦截要在发请求之前");

  // 两点对位面板（点射、读坐标）与 AI 预览窗的开刻 / 走边框也按同一判断拦下
  const registration = readPageSource("shared/device/useRegistration.js");
  assert.match(registration, /const blocked = disabled \|\| Boolean\(working\) \|\| Boolean\(elsewhereKey\);/);
  const monitor = readPageSource("features/make/MakeMoreSheet.jsx");
  const panel = monitor.slice(monitor.indexOf("<RegistrationPanel"), monitor.indexOf("/>", monitor.indexOf("<RegistrationPanel")));
  assert.match(panel, /connectionStatus=\{connectionStatus\}/, "工作台要把连接状态交给对位面板");
  const drawSend = readPageSource("features/draw/DrawSendCard.jsx");
  const drawReg = drawSend.slice(drawSend.indexOf("registration={canActOnWorkflow ? {"), drawSend.indexOf("} : null} />"));
  assert.match(drawReg, /\n\s+connectionStatus,/, "画板要把连接状态交给对位面板");
  assert.match(drawReg, /disabled: busy \|\| previewStale \|\| jobActive \|\| externalBusy,/);
  const aiPreview = readPageSource("app/AiPreviewCenter.jsx");
  assert.equal((aiPreview.match(/= connectedElsewhereMessage\(liveConn\.label\);/g) || []).length, 3, "AI 预览开刻一次、走边框确认前后各一次");
});

test("useConnectionLifecycle 自动断开：只切另一张通道卡不断开；改当前连接通道时忙碌或失败恢复原状态", async () => {
  const { createHookHost, flushTick, withMockBrowser } = await import("./_hookHost.mjs");
  const [{ useConnectionLifecycle }, { DEVICE_LOG_EVENT }] = await Promise.all([
    ssrLoadModule("/src/app/useConnectionLifecycle.js"),
    ssrLoadModule("/src/shared/device/deviceConnection.js"),
  ]);

  await withMockBrowser({}, async ({ win, storage }) => {
    const logged = [];
    win.addEventListener(DEVICE_LOG_EVENT, (ev) => {
      if (ev?.detail) logged.push(ev.detail);
    });
    const setConn = (patch) => {
      const next = { ...readUnifiedConnection(storage), ...patch };
      writeUnifiedConnection(next, storage);
      win.dispatchEvent(new Event("storage"));
    };
    writeUnifiedConnection(
      { connection_mode: "serial", port: "COM3", baudrate: "115200", network_host: "<device-ip>", network_telnet_port: "23" },
      storage,
    );

    const initialStatus = {
      connected: true,
      ownedBySession: true,
      targetKey: "serial:COM3:115200",
      summary: "已连接",
    };
    let status = initialStatus;
    const statusRef = { current: initialStatus };
    const setStatus = (next) => {
      status = typeof next === "function" ? next(status) : next;
      statusRef.current = status;
    };
    const canEditRef = { current: true };
    let disconnectMode = "busy";
    let disconnectCalls = 0;

    const postJsonStub = async (url) => {
      if (url === "/api/connection/disconnect") {
        disconnectCalls += 1;
        if (disconnectMode === "busy") {
          return { ok: false, status: 409, data: { success: false, result: "有运行中任务", detail: { error_code: "device_busy" } } };
        }
        if (disconnectMode === "fail") {
          throw new Error("boom");
        }
        return { ok: true, status: 200, data: { success: true, result: "已断开" } };
      }
      return { ok: true, status: 200, data: { success: true, result: {} } };
    };

    const host = createHookHost(() =>
      useConnectionLifecycle({
        connectionStatusRef: statusRef,
        setConnectionStatus: setStatus,
        canEditOperatorSettingsRef: canEditRef,
        probeDelayMs: 60_000,
        postJsonFn: postJsonStub,
      }),
    );
    try {
      host.render({});
      host.current().cancelStartupProbe();

      // 1. 仅切到另一张网络通道卡（纯查看）：不动连接状态，不发断开请求
      setConn({ connection_mode: "network" });
      await flushTick(15);
      assert.equal(disconnectCalls, 0, "切另一通道卡不得自动断开当前已连接串口");
      assert.equal(status, initialStatus);

      // 2. 改当前已连接串口 COM3 -> COM4，后端忙碌 409：先复位，返回忙碌后恢复原已连接状态并记 warn 日志
      setConn({ connection_mode: "serial", port: "COM4" });
      await flushTick(20);
      assert.equal(disconnectCalls, 1);
      assert.equal(status, initialStatus, "后端忙碌时必须恢复原连接状态");
      assert.ok(
        logged.some((item) => item.level === "warn" && item.message.includes("未断开当前连接")),
        "忙碌恢复时应记录告警日志",
      );

      // 3. 改回 COM5，断开请求抛错：同样恢复原已连接状态
      disconnectMode = "fail";
      setConn({ connection_mode: "serial", port: "COM5" });
      await flushTick(20);
      assert.equal(disconnectCalls, 2);
      assert.equal(status, initialStatus, "断开失败时必须恢复原连接状态");

      // 4. 改到 COM6，断开成功：保持未连接复位态
      disconnectMode = "ok";
      setConn({ connection_mode: "serial", port: "COM6" });
      await flushTick(20);
      assert.equal(disconnectCalls, 3);
      assert.equal(status.connected, false);
      assert.match(status.summary, /连接参数已更改/);
    } finally {
      host.unmount();
    }
  });

  // 忙碌（409）与失败都不是 ok，调用方据此恢复状态
  const busy = await disconnectControllerConnection(async () => ({
    ok: false,
    status: 409,
    data: { success: false, result: "有运行中任务", detail: { error_code: "device_busy" } },
  }));
  assert.equal(busy.ok, false);
  assert.equal(busy.busy, true);
  const failed = await disconnectControllerConnection(async () => {
    throw new Error("boom");
  });
  assert.equal(failed.ok, false);
});

test("dualChannelCardsView 与 connectedChannelTargetChanged 对大小写等价的 COM 口与主机名不误判脱敏或断连", async () => {
  const { connectedChannelTargetChanged, dualChannelCardsView } = await import("../src/shared/device/deviceConnection.js");
  const cards = dualChannelCardsView(
    {
      connection_mode: "network",
      port: "com3",
      baudrate: "115200",
      network_host: "Laser.LOCAL",
      network_telnet_port: "23",
    },
    {
      connected: true,
      mode: "serial",
      targetKey: "serial:COM3:115200",
    },
  );
  const serialCard = cards.find((c) => c.mode === "serial");
  const netCard = cards.find((c) => c.mode === "network");
  assert.equal(serialCard.connected, true, "com3 与后端标准键 COM3 必须识别为同一已连接通道");
  assert.equal(netCard.connected, false);

  assert.equal(
    connectedChannelTargetChanged({
      prev: { mode: "serial", serialKey: "serial:com3:115200", networkKey: "network:laser.local:23" },
      next: { mode: "serial", serialKey: "serial:COM3:115200", networkKey: "network:laser.local:23" },
      statusTargetKey: "serial:COM3:115200",
    }),
    false,
    "仅大小写规范化变化不得误判为切换了已连接设备导致断开串口",
  );
  assert.equal(
    connectedChannelTargetChanged({
      prev: { mode: "network", serialKey: "serial:COM3:115200", networkKey: "network:Laser.LOCAL:23" },
      next: { mode: "network", serialKey: "serial:COM3:115200", networkKey: "network:laser.local:23" },
      statusTargetKey: "network:laser.local:23",
    }),
    false,
  );
});

test("开刻确认框的目标与确认后复核取自同一时刻；点动解锁绑定确认过的目标，换目标即重新上锁", async () => {
  const { readPageSource } = await import("./pageSource.mjs");
  const sendHook = readPageSource("engrave/useEngraveSend.js");
  // 等刀路落盘之后再取目标：确认框文字、软限位提示与 expectedTargetKey 都来自同一份 liveForm
  assert.match(
    sendHook,
    /const liveForm = connectionFormRef\?\.current;\s*const expectedTargetKey = connectionTargetKey\(liveForm\);\s*const targetName = drawTargetReady\(liveForm\) \? drawTargetLabel\(liveForm\) : "";\s*const safetyWarning = resolveSoftLimitSendWarning\(liveForm, undefined, connectionStatusRef\?\.current\);/,
  );

  const panel = readPageSource("shared/device/useRegistration.js");
  assert.match(panel, /const jogArmed = Boolean\(jogArmedKey\) && jogArmedKey === currentTargetKey;/);
  assert.match(panel, /if \(jogArmedKey && jogArmedKey !== currentTargetKey\) setJogArmedKey\(""\);/);
  assert.doesNotMatch(panel, /useState\(false\);\s*\n\s*const \[step/, "不得退回与目标无关的布尔解锁状态");
});

test("A2-5：前后端 target_key 规范化一致（剥 \\\\.\\ 与大写 COMn，保留 Unix 大小写，主机小写去括号，并合并旧等价键）", async () => {
  const {
    WORKSPACE_LIMITS_KEY,
    channelTargetKeys,
    connectionTargetKey,
    readRawLocalWorkspaceLimitsStore,
  } = await import("../src/shared/device/deviceConnection.js");

  assert.equal(
    connectionTargetKey({ connection_mode: "serial", port: "\\\\.\\com10", baudrate: "115200" }),
    "serial:COM10:115200",
  );
  assert.equal(
    connectionTargetKey({ connection_mode: "serial", port: "com3", baudrate: "115200" }),
    "serial:COM3:115200",
  );
  assert.equal(
    connectionTargetKey({ connection_mode: "serial", port: "/dev/cu.usbserial-AbC", baudrate: "115200" }),
    "serial:/dev/cu.usbserial-AbC:115200",
    "macOS / Linux 串口路径区分大小写，不得转大小写",
  );
  assert.equal(
    connectionTargetKey({ connection_mode: "network", network_host: "[FE80::1]", network_telnet_port: "23" }),
    "network:[fe80::1]:23",
  );
  assert.equal(
    connectionTargetKey({ connection_mode: "network", network_host: "FluidNC.LOCAL", network_telnet_port: "23" }),
    "network:fluidnc.local:23",
  );
  assert.equal(connectionTargetKey("serial:\\\\.\\com7:115200"), "serial:COM7:115200");
  assert.equal(connectionTargetKey("network:[FE80::1]:23"), "network:[fe80::1]:23");

  const ch = channelTargetKeys({
    mode: "serial",
    serialPort: "\\\\.\\com4",
    baudrate: 115200,
    networkHost: "Laser.LOCAL",
    telnetPort: 23,
  });
  assert.equal(ch.serialKey, "serial:COM4:115200");
  assert.equal(ch.networkKey, "network:laser.local:23");

  const mem = {};
  const storage = {
    getItem: (k) => (k in mem ? mem[k] : null),
    setItem: (k, v) => { mem[k] = String(v); },
  };
  storage.setItem(
    WORKSPACE_LIMITS_KEY,
    JSON.stringify({
      targets: {
        "serial:com5:115200": { hardware: { x: 200, y: 180 }, manual: {}, updated_at: 100 },
        "serial:\\\\.\\COM5:115200": { hardware: { x: 300 }, manual: { y: 250 }, updated_at: 200 },
      },
    }),
  );
  const loaded = readRawLocalWorkspaceLimitsStore(storage);
  assert.deepEqual(Object.keys(loaded.targets), ["serial:COM5:115200"]);
  assert.equal(loaded.targets["serial:COM5:115200"].hardware.x, 300);
  assert.equal(loaded.targets["serial:COM5:115200"].hardware.y, 180);
  assert.equal(loaded.targets["serial:COM5:115200"].manual, undefined, "本地硬件握手缓存不读取旧 manual 槽位");
});

test("F11：IPv6 目标键保留单层方括号，无括号多冒号旧键按无端口处理不乱拆端口", async () => {
  const {
    backendTargetMatchesLocal,
    channelTargetKeys,
    connectionTargetKey,
    normalizeTargetKey,
  } = await import("../src/shared/device/deviceConnection.js");

  assert.equal(
    connectionTargetKey({ connection_mode: "network", network_host: "[FE80::1]", network_telnet_port: "23" }),
    "network:[fe80::1]:23",
  );
  assert.equal(
    connectionTargetKey({ connection_mode: "network", network_host: "fe80::1", network_telnet_port: "23" }),
    "network:[fe80::1]:23",
  );
  assert.equal(normalizeTargetKey("network:[FE80::1]:23"), "network:[fe80::1]:23");
  assert.equal(normalizeTargetKey("network:[[FE80::1]]:23"), "network:[fe80::1]:23");
  assert.equal(
    normalizeTargetKey("network:fe80::1"),
    "network:[fe80::1]",
    "无括号多冒号旧键应按无端口 IPv6 处理，绝不能把末段 1 拆成端口",
  );
  assert.equal(
    normalizeTargetKey("network:2001:db8::23"),
    "network:[2001:db8::23]",
    "无括号多冒号旧键末段像端口号也不得误拆",
  );
  assert.equal(
    backendTargetMatchesLocal("network:[fe80::1]:23", "network:[FE80::1]:23"),
    true,
  );
  assert.equal(
    backendTargetMatchesLocal("network:[fe80::1]:23", "network:fe80::1"),
    false,
    "无端口旧 IPv6 键不得误匹配带端口目标",
  );
  assert.equal(
    backendTargetMatchesLocal("network:[fe80:]:1", "network:fe80::1"),
    false,
    "无端口旧 IPv6 键不得被拆成 host=fe80: port=1",
  );
  const ch = channelTargetKeys({
    mode: "network",
    serialPort: "",
    baudrate: 115200,
    networkHost: "FE80::1",
    telnetPort: 23,
  });
  assert.equal(ch.networkKey, "network:[fe80::1]:23");
});

test("C1-2：resolveAirAssistCapability 刷新后回退本地缓存、跨通道不串台，且 system/info 补握手回传刷新本地能力缓存", async () => {
  const dc = await import("../src/shared/device/deviceConnection.js");
  const mem = {};
  const storage = {
    getItem: (k) => (k in mem ? mem[k] : null),
    setItem: (k, v) => { mem[k] = String(v); },
  };
  const netForm = {
    connection_mode: "network",
    network_host: "10.0.5.8",
    network_telnet_port: "23",
    port: "COM3",
    baudrate: "115200",
  };
  const serialForm = { ...netForm, connection_mode: "serial" };

  dc.syncHardwareMachineFeatures(
    { axes: ["x", "y"], speed_map: "0=0% 1000=100%", has_air_assist: true, air_assist: { state: "present", command: "M8" } },
    netForm,
    storage,
  );
  dc.syncHardwareMachineFeatures(
    { has_air_assist: false, air_assist: { state: "absent", command: null } },
    serialForm,
    storage,
  );

  // 1. 刷新页面后 liveStatus.connected=true 但尚未带 airAssist/features -> 必须回退本地缓存，不能变灰 unknown
  assert.deepEqual(
    dc.resolveAirAssistCapability(
      netForm,
      { connected: true, targetKey: "network:10.0.5.8:23", summary: "已连接" },
      storage,
    ),
    { state: "present", command: "M8" },
  );

  // 2. 跨通道不匹配：连着网口（M8），当前表单选串口（absent）-> 不能串用网口 liveStatus，应回退串口自身缓存
  assert.deepEqual(
    dc.resolveAirAssistCapability(
      serialForm,
      {
        connected: true,
        targetKey: "network:10.0.5.8:23",
        airAssist: { state: "present", command: "M8" },
      },
      storage,
    ),
    { state: "absent", command: null },
  );

  // 3. 通道一致且有实时数据 -> 优先实时值（即使缓存仍是旧值）
  assert.deepEqual(
    dc.resolveAirAssistCapability(
      netForm,
      {
        connected: true,
        targetKey: "network:10.0.5.8:23",
        airAssist: { state: "absent", command: null },
      },
      storage,
    ),
    { state: "absent", command: null },
  );

  // 4. 补握手完成后通过 /api/system/info 回传 verified_connection_capabilities 刷新本地能力与行程缓存（保留已有 axes/speed_map）
  assert.equal(typeof dc.syncVerifiedCapabilitiesFromSystemInfo, "function");
  const synced = dc.syncVerifiedCapabilitiesFromSystemInfo(
    {
      target_key: "network:10.0.5.8:23",
      verified_at: 1700000123,
      air_assist: { state: "present", command: "M7" },
      machine_limits: { x_travel_mm: 320, y_travel_mm: 240, x_accel_mm_s2: 1800 },
    },
    storage,
  );
  assert.equal(synced.updated, true);
  const featAfter = dc.resolveMachineFeaturesForTarget(storage, netForm);
  assert.deepEqual(featAfter.air_assist, { state: "present", command: "M7" });
  assert.deepEqual(featAfter.axes, ["x", "y"], "增量更新气泵时应保留既有 axes 特征");
  assert.equal(featAfter.speed_map, "0=0% 1000=100%");
  const limitsAfter = dc.resolveWorkspaceLimitsForTarget(storage, netForm);
  assert.equal(limitsAfter.hardware.x, 320);
  assert.equal(limitsAfter.hardware.y, 240);

  // 行为校验：useSystemInfo 收到 /api/system/info 的 verified_connection_capabilities 后真实同步本地气泵与行程缓存
  const { createHookHost, flushTick, withMockBrowser } = await import("./_hookHost.mjs");
  const { useSystemInfo } = await ssrLoadModule("/src/app/useSystemInfo.js");
  await withMockBrowser({}, async ({ storage: hookStorage }) => {
    const hookForm = { connection_mode: "network", network_host: "10.0.5.9", network_telnet_port: "23" };
    const host = createHookHost(() =>
      useSystemInfo({
        targetKeyRef: { current: "network:10.0.5.9:23" },
        getJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: {
              mcp: { configured: false, connected: false },
              verified_connection_capabilities: {
                target_key: "network:10.0.5.9:23",
                verified_at: 1700000456,
                air_assist: { state: "present", command: "M8" },
                machine_limits: { x_travel_mm: 410, y_travel_mm: 390 },
              },
            },
          },
        }),
        postJsonFn: async () => ({ ok: true, data: { success: true, result: {} } }),
      }),
    );
    try {
      host.render({});
      await flushTick(20);
      const hookFeat = dc.resolveMachineFeaturesForTarget(hookStorage, hookForm);
      assert.deepEqual(hookFeat.air_assist, { state: "present", command: "M8" });
      const hookLimits = dc.resolveWorkspaceLimitsForTarget(hookStorage, hookForm);
      assert.equal(hookLimits.hardware.x, 410);
      assert.equal(hookLimits.hardware.y, 390);
    } finally {
      host.unmount();
    }
  });
});

test("C1-7：同址换机清运动参数广播时叠加后端手填运动参数，且 probeControllerConnection 透出后端换机清档案信号", async () => {
  const dc = await import("../src/shared/device/deviceConnection.js");
  const { resetRuntimeMachineState } = await import("../src/shared/device/machineProfileSync.js");

  const mem = {};
  const fakeLocalStorage = {
    getItem: (k) => (k in mem ? mem[k] : null),
    setItem: (k, v) => { mem[k] = String(v); },
    removeItem: (k) => { delete mem[k]; },
  };
  const dispatched = [];
  const prevWindow = globalThis.window;
  const prevStorage = globalThis.localStorage;
  const prevCustomEvent = globalThis.CustomEvent;
  try {
    globalThis.localStorage = fakeLocalStorage;
    if (typeof globalThis.CustomEvent !== "function") {
      globalThis.CustomEvent = class CustomEvent {
        constructor(type, init = {}) {
          this.type = type;
          this.detail = init.detail;
        }
      };
    }
    globalThis.window = {
      dispatchEvent: (ev) => {
        dispatched.push(ev);
        return true;
      },
    };
    resetRuntimeMachineState();

    const formA = { connection_mode: "network", network_host: "10.0.0.1", network_telnet_port: "23" };
    // 先登记机器 A 身份，并在本地存 A/B 两台机器的固件运动参数
    dc.syncHardwareWorkspaceLimits(
      { x_travel_mm: 200, y_travel_mm: 200 },
      formA,
      undefined,
      { identity: { firmware: "FluidNC", version: "3.9", machine_name: "Bench-A" } },
    );
    fakeLocalStorage.setItem(
      dc.MACHINE_MOTION_KEY,
      JSON.stringify({
        targets: {
          "network:10.0.0.1:23": { motion: { x_accel_mm_s2: 1000, y_accel_mm_s2: 1000 }, updated_at: 100 },
          "network:10.0.0.2:23": { motion: { x_accel_mm_s2: 1200, y_accel_mm_s2: 1200 }, updated_at: 200 },
        },
      }),
    );
    // 后端档案里机器 B 有手填加速度 2400，机器 A 换机清零时不得把广播里的机器 B 2400 冲成 1200
    dc.registerBackendWorkspaceManualReader(() => ({
      targets: {
        "network:10.0.0.2:23": {
          manual_motion: { x_accel_mm_s2: 2400, y_accel_mm_s2: 2400 },
          updated_at: 300,
        },
      },
    }));

    dispatched.length = 0;
    dc.syncHardwareWorkspaceLimits(
      { x_travel_mm: 300, y_travel_mm: 200 },
      formA,
      undefined,
      { identity: { firmware: "FluidNC", version: "3.9", machine_name: "Bench-B" } },
    );
    const motionEvent = dispatched.find((ev) => ev?.type === dc.MACHINE_MOTION_EVENT);
    assert.ok(motionEvent, "换机清旧运动参数时应广播 MACHINE_MOTION_EVENT");
    assert.equal(motionEvent.detail?.targets?.["network:10.0.0.1:23"], undefined, "换机目标的旧运动参数应被清除");
    assert.equal(
      motionEvent.detail?.targets?.["network:10.0.0.2:23"]?.motion?.x_accel_mm_s2,
      2400,
      "广播 MACHINE_MOTION_EVENT 时必须叠加后端手填运动参数，不得丢失其他目标的后端加速度",
    );

    // probeControllerConnection 消费后端返回的换机清档案信号（即使本地无旧身份缓存，如手机端）
    const outcome = await dc.probeControllerConnection(
      async () => ({
        ok: true,
        data: {
          success: true,
          result: {
            network_connected: true,
            summary: "FluidNC 就绪",
            identity: { firmware: "FluidNC", version: "3.9", machine_name: "Bench-B" },
            machine_swapped: true,
            profile_cleared: true,
            machine_swap_notice: "检测到同地址换了机器，已清旧档案（原 Bench-A → 新 Bench-B）",
            machine_profiles: { targets: {} },
          },
        },
      }),
      { connection_mode: "network", network_host: "10.0.0.9", network_telnet_port: "23" },
    );
    assert.equal(outcome.connected, true);
    assert.equal(outcome.machineSwapped, true);
    assert.equal(outcome.profileClearedByBackend, true);
    assert.match(outcome.identityChangedNotice, /换了机器，已清旧档案/);
    assert.match(outcome.text, /换了机器，已清旧档案/);
    assert.equal(outcome.bannerTone, "warn");
    assert.deepEqual(outcome.machineProfiles, { targets: {} });
  } finally {
    dc.registerBackendWorkspaceManualReader(null);
    resetRuntimeMachineState();
    globalThis.window = prevWindow;
    globalThis.localStorage = prevStorage;
    globalThis.CustomEvent = prevCustomEvent;
  }
});

test("窄化 localStorage 与默认存储透传：syncVerifiedCapabilitiesFromSystemInfo 默认广播保留后端手填且不写 manual 进 localStorage", async () => {
  const dc = await import("../src/shared/device/deviceConnection.js");
  const storage = memoryStorage({
    "laser-forge-conn-mode": "network",
    "laser-forge-host": "10.0.9.2",
    "laser-forge-telnet-port": "23",
  });
  const dispatched = [];
  const prevWindow = globalThis.window;
  const prevStorage = globalThis.localStorage;
  const prevCustomEvent = globalThis.CustomEvent;
  try {
    globalThis.localStorage = storage;
    if (typeof globalThis.CustomEvent !== "function") {
      globalThis.CustomEvent = class CustomEvent {
        constructor(type, init = {}) {
          this.type = type;
          this.detail = init.detail;
        }
      };
    }
    globalThis.window = {
      dispatchEvent: (ev) => {
        dispatched.push(ev);
        return true;
      },
    };
    const key = "network:10.0.9.2:23";
    dc.registerBackendWorkspaceManualReader(() => ({
      targets: {
        [key]: { manual_travel: { x_travel_mm: 420, y_travel_mm: 280 }, updated_at: 50 },
      },
    }));

    // 默认省略 storage（与 main.jsx 调用一致）：更新硬件缓存，同时广播的 WORKSPACE_LIMITS_EVENT 叠加后端手填
    const synced = dc.syncVerifiedCapabilitiesFromSystemInfo({
      target_key: key,
      air_assist: { state: "present", command: "M8" },
      machine_limits: { x_travel_mm: 300, y_travel_mm: 200 },
    });
    assert.equal(synced.updated, true);

    const rawPersisted = JSON.parse(storage.getItem(dc.WORKSPACE_LIMITS_KEY));
    assert.deepEqual(rawPersisted.targets[key].hardware, { x: 300, y: 200 });
    assert.equal("manual" in rawPersisted.targets[key], false, "localStorage 仅写硬件握手缓存，绝不写入 manual");

    const wsEvent = dispatched.find((ev) => ev?.type === dc.WORKSPACE_LIMITS_EVENT);
    assert.ok(wsEvent, "补握手更新固件行程时应广播 WORKSPACE_LIMITS_EVENT");
    assert.deepEqual(wsEvent.detail?.targets?.[key]?.manual, { x: 420, y: 280 }, "默认存储广播须保留后端手填行程");
    assert.deepEqual(wsEvent.detail?.targets?.[key]?.hardware, { x: 300, y: 200 });

    // 省略 target 时按统一连接存储目标解析
    const fallbackSynced = dc.syncHardwareWorkspaceLimits({ x_travel_mm: 310 }, undefined, undefined, {
      probed: true,
      softLimitsEnabled: false,
    });
    assert.equal(fallbackSynced.target_key, key);
    assert.equal(fallbackSynced.x_travel_mm, 420);
    assert.equal(fallbackSynced.hardware.x, 310);
    assert.equal(
      dc.resolveSoftLimitSendWarning(),
      "固件未报告行程且软限位未开启，越界不会被拦截",
      "软限位提示仅看硬件握手缓存，不被后端手填行程遮蔽",
    );
  } finally {
    dc.registerBackendWorkspaceManualReader(null);
    globalThis.window = prevWindow;
    globalThis.localStorage = prevStorage;
    globalThis.CustomEvent = prevCustomEvent;
  }
});
