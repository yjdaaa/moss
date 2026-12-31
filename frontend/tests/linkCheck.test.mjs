import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  findLinkCapacity,
  findRegisteredMachine,
  formatLinkHistoryTime,
  linkCapacityParts,
  linkCapacityText,
  linkCheckBody,
  linkCheckTarget,
  linkHistoryText,
  linkMachineName,
} from "../src/shared/device/linkCheck.js";

const FRONTEND_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("机器体检（r108）：机器标识与后端 describe 同格式，请求体带确认与连接字段", () => {
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: " 192.168.1.10 ", network_telnet_port: 23 }), "192.168.1.10:23");
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: "[fe80::1]", network_telnet_port: 23 }), "[fe80::1]:23");
  assert.equal(linkCheckTarget({ connection_mode: "serial", port: "COM3", baudrate: 115200 }), "COM3@115200");
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: "", network_telnet_port: 23 }), "");
  assert.equal(linkCheckTarget({ connection_mode: "serial", port: "", baudrate: 115200 }), "");
  assert.deepEqual(linkCheckBody({ connection_mode: "serial", port: " COM3 ", baudrate: 115200, network_host: "x" }), {
    confirmed: true, connection_mode: "serial", port: "COM3", baudrate: 115200,
  });
  assert.deepEqual(linkCheckBody({ connection_mode: "network", network_host: "10.0.0.5", network_telnet_port: 23, port: "COM3" }), {
    confirmed: true, connection_mode: "network", network_host: "10.0.0.5", network_telnet_port: 23,
  });
});

test("机器体检（r108）：按机器找记录，结果说明写清每秒行数、照片建议速度与串口限制", () => {
  const status = { targets: [{ target: "10.0.0.5:23", lines_per_sec: 812.4, photo_feed_hint_mm_per_min: 4140 }] };
  assert.equal(findLinkCapacity(status, "10.0.0.5:23").lines_per_sec, 812.4);
  assert.equal(findLinkCapacity(status, "10.0.0.6:23"), null);
  assert.equal(findLinkCapacity(null, "10.0.0.5:23"), null);
  assert.equal(linkCapacityText(status.targets[0]), "每秒约能送 812 行 · 照片（0.1 mm 行距）建议不超过 4140 mm/min");
  assert.equal(
    linkCapacityText({ lines_per_sec: 720, measured_lines_per_sec: 1500, serial_lines_limit: 720, photo_feed_hint_mm_per_min: 3670 }),
    "每秒约能送 720 行 · 照片（0.1 mm 行距）建议不超过 3670 mm/min · 受串口波特率限制",
  );
  assert.equal(linkCapacityText(null), null);
  assert.equal(linkCapacityText({ lines_per_sec: 0 }), null);
  assert.deepEqual(linkCapacityParts(status.targets[0]), {
    shortValue: "812 行/秒",
    detailText: "每秒约能送 812 行 · 照片（0.1 mm 行距）建议不超过 4140 mm/min",
  });
  assert.equal(linkCapacityParts(null), null);
});

test("机器体检（r109）：取机器名优先名册 display_name、无则回退连接描述，历史最多展示最近 5 条", () => {
  assert.equal(
    linkMachineName({ machine: { id: "m-1", display_name: "Bench-3020" } }, "10.0.0.5:23"),
    "Bench-3020",
  );
  assert.equal(
    linkMachineName(null, "10.0.0.5:23", { id: "m-1", display_name: "  Studio-A  " }),
    "Studio-A",
  );
  assert.equal(linkMachineName({ machine: { display_name: "  " } }, "10.0.0.5:23"), "10.0.0.5:23");
  assert.equal(linkMachineName(null, "COM3@115200"), "COM3@115200");

  const registry = {
    machines: [
      {
        id: "m-2",
        display_name: "Workshop-Laser",
        addresses: [
          { target: "10.0.0.8:23", kind: "network", last_seen_at: 100 },
          { target: "COM4@115200", kind: "serial", last_seen_at: 200 },
        ],
      },
    ],
  };
  assert.deepEqual(findRegisteredMachine(registry, "com4@115200"), {
    id: "m-2",
    display_name: "Workshop-Laser",
  });
  assert.equal(findRegisteredMachine(registry, "10.0.0.99:23"), null);

  const registryWithClass = {
    machines: [
      {
        id: "m-3",
        display_name: "Studio-CO2",
        laser_class: "co2",
        addresses: [{ target: "10.0.0.15:23", kind: "network", last_seen_at: 300 }],
      },
    ],
  };
  assert.deepEqual(findRegisteredMachine(registryWithClass, "10.0.0.15:23"), {
    id: "m-3",
    display_name: "Studio-CO2",
    laser_class: "co2",
  });

  const registryWithMaterials = {
    machines: [
      {
        id: "m-4",
        display_name: "Studio-Lab",
        laser_class: "diode_high",
        materials: {
          "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, source: "test_card", updated_at: 100 },
        },
        addresses: [{ target: "10.0.0.20:23", kind: "network", last_seen_at: 400 }],
      },
    ],
  };
  assert.deepEqual(findRegisteredMachine(registryWithMaterials, "10.0.0.20:23"), {
    id: "m-4",
    display_name: "Studio-Lab",
    laser_class: "diode_high",
    materials: {
      "椴木|3|raster": { laser_max_power: 480, feed_rate: 2100, passes: 1, source: "test_card", updated_at: 100 },
    },
  });

  // 本地时间格式化：用本地构造器确保任意时区稳定断言
  const ts = (month, day, hour, minute) => Math.floor(new Date(2026, month - 1, day, hour, minute, 0).getTime() / 1000);
  assert.equal(formatLinkHistoryTime(ts(3, 5, 9, 4)), "3/5 09:04");
  assert.equal(formatLinkHistoryTime(0), "");
  assert.equal(formatLinkHistoryTime(null), "");

  assert.equal(linkHistoryText(null), null);
  assert.equal(linkHistoryText({ history: [] }), null);
  assert.equal(linkHistoryText([{ measured_at: 0, lines_per_sec: 100 }]), null);

  const two = linkHistoryText({
    history: [
      { measured_at: ts(12, 13, 14, 5), lines_per_sec: 802.4 },
      { measured_at: ts(12, 13, 14, 30), lines_per_sec: 815.6 },
    ],
  });
  assert.equal(two, "最近 2 次：12/13 14:30 约 816 行/秒 · 12/13 14:05 约 802 行/秒");

  // 超过 5 条只取最近 5 条，最新在前
  const seven = Array.from({ length: 7 }, (_, i) => ({
    measured_at: ts(12, 13, 10, i),
    lines_per_sec: 500 + i * 10,
  }));
  const formatted = linkHistoryText(seven);
  assert.equal(
    formatted,
    "最近 5 次：12/13 10:06 约 560 行/秒 · 12/13 10:05 约 550 行/秒 · 12/13 10:04 约 540 行/秒 · 12/13 10:03 约 530 行/秒 · 12/13 10:02 约 520 行/秒",
  );
  assert.ok(!formatted.includes("约 500 行/秒") && !formatted.includes("约 510 行/秒"));
});

test("AI 中心：机器体检卡片、设备连接面板入口与 AI 中心页两个分组渲染符合约定", async () => {
  const prevStorage = globalThis.localStorage;
  const mem = new Map([
    ["laser-forge-conn-mode", "network"],
    ["laser-forge-host", "192.168.1.10"],
    ["laser-forge-telnet-port", "23"],
  ]);
  globalThis.localStorage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
    removeItem: (k) => mem.delete(k),
  };

  const server = await getViteSsrServer();
  try {
    const { MachineCheckupCard } = await server.ssrLoadModule("/src/shared/ai/components/MachineCheckupCard.jsx");
    const { TestBurnSheet } = await server.ssrLoadModule("/src/features/materials/TestBurnSheet.jsx");
    const { AiCenterPage } = await server.ssrLoadModule("/src/pages/AiCenterPage.jsx");
    const { createInitialLabMatrixState } = await server.ssrLoadModule("/src/features/materials/lab/useLabMatrixState.js");
    const { TestBurnBoard } = await server.ssrLoadModule("/src/features/materials/TestBurnBoard.jsx");
    const { requestMaterialLabIntent, takeMaterialLabIntent } = await server.ssrLoadModule("/src/features/materials/materialLabState.js");
    const { DeviceConnectionModal } = await server.ssrLoadModule("/src/app/DeviceConnectionModal.jsx");
    const { resolveRoute } = await server.ssrLoadModule("/src/app/routes.js");

    // 1) 未连接时机器体检子卡只显示提示，不重复画连接设备按钮（由 AI 调机顶部统一栏提供）
    const disconnectedHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: false },
      }),
    );
    assert.match(disconnectedHtml, /id="ai-link-check"/);
    assert.match(disconnectedHtml, /id="ai-link-check-result"[^>]*>先连接雕刻机再体检</);
    assert.doesNotMatch(disconnectedHtml, /id="ai-link-check-connect"/);
    assert.doesNotMatch(disconnectedHtml, /id="ai-link-check-btn"/);

    // 2) 已连接时显示测通信速度按钮与安全提示标题；有进行中任务时按钮禁用
    const connectedHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: true, targetKey: "network:192.168.1.10:23" },
        hasActiveJob: false,
      }),
    );
    assert.match(connectedHtml, /id="ai-link-check-btn"/);
    assert.match(connectedHtml, /只发停顿 0 秒的指令（G4），激光头不动、不出光/);
    assert.doesNotMatch(connectedHtml, /id="ai-link-check-history"/);
    assert.doesNotMatch(connectedHtml, /disabled=""[^>]*id="ai-link-check-btn"|id="ai-link-check-btn"[^>]*disabled=""/);

    const cardSrc = readFileSync(path.join(FRONTEND_ROOT, "src/shared/ai/components/MachineCheckupCard.jsx"), "utf8");
    assert.match(cardSrc, /id="ai-link-check-history"/);

    const busyHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: true, targetKey: "network:192.168.1.10:23" },
        hasActiveJob: true,
      }),
    );
    assert.match(busyHtml, /disabled=""[^>]*id="ai-link-check-btn"|id="ai-link-check-btn"[^>]*disabled=""/);

    // 3) AI 中心页包含 ai-tuning / ai-testing 两个分组；AI 调机顶部统一展示连接状态与唯一连接入口，无重复按钮
    const renderTool = (tool) => renderToStaticMarkup(
      React.createElement(AiCenterPage, { tool,
        voiceEnabled: false,
        voiceMode: null,
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
        onOpenConnection: () => {},
      }),
    );
    const webAiPageHtml = renderTool("checkup");
    const list = renderTool("");
    const testing = renderTool("testing");
    assert.doesNotMatch(webAiPageHtml, /ai-center-lead|AI 中心集中放/, "不放介绍空话（r136）");
    assert.equal((webAiPageHtml.match(/>连接设备</g) || []).length, 1, "整页只留一个连接设备按钮");
    assert.equal((webAiPageHtml.match(/>未连接</g) || []).length, 1, "整页只有一处未连接状态");
    assert.match(list, /advanced-checkup/);
    assert.match(list, /advanced-testing/);
    assert.match(list, /advanced-records/);
    assert.doesNotMatch(list, /advanced-card|advanced-read/, "综合测试卡与拍照读卡已并入材料页试刻，不再放在设置 → 高级");
    assert.match(webAiPageHtml, /id="ai-tuning-connection-bar"/);
    assert.match(webAiPageHtml, /id="ai-tuning-machine"[^>]*>未连接</);
    assert.match(webAiPageHtml, /id="ai-tuning-connect"[\s\S]*?连接设备/);
    assert.match(webAiPageHtml, /id="ai-link-check"/);
    assert.ok(
      webAiPageHtml.indexOf('id="ai-tuning-connection-bar"') < webAiPageHtml.indexOf('id="ai-link-check"'),
      "统一连接状态栏必须位于 AI 调机顶部",
    );
    // 联调内容直接平铺在「AI 测试与验收」内，不再套外层折叠栏与重复页名
    assert.doesNotMatch(testing, /id="voice-group-ai-bench-hub"|AI 联调与测试|data-voice-group-header/);
    assert.match(testing, /id="voice-group-ai-testing"[\s\S]*?id="voice-ai-bench-card"[\s\S]*?id="voice-laser-bench-box"/);
    assert.match(testing, /空跑/);
    assert.match(testing, /复制测试说明/);
    assert.match(testing, /id="ai-hardware-acceptance"/);
    assert.doesNotMatch(testing, /voice-ai-bench-checklist|voice-debug-inject-switch/);

    // 已连接且带已登记机器名时，AI 调机顶部状态栏显示机器名并用 title 保留连接描述，且隐藏连接设备按钮
    const webAiConnectedHtml = renderToStaticMarkup(
      React.createElement(AiCenterPage, { tool: "checkup",
        voiceEnabled: false,
        voiceMode: null,
        connectionStatus: {
          connected: true,
          targetKey: "network:192.168.1.10:23",
          machine: { id: "m-1", display_name: "Studio-3020", kind: "network" },
        },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
        onOpenConnection: () => {},
      }),
    );
    assert.match(webAiConnectedHtml, /id="ai-tuning-machine"[^>]*title="192\.168\.1\.10:23"[^>]*>Studio-3020</);
    assert.doesNotMatch(webAiConnectedHtml, /id="ai-tuning-connect"/);

    // 3b) 综合测试卡并入材料页试刻弹层（TestBurnSheet）：保留激光器功率档、空库/读库失败/未连接明确去处与安全守卫
    const baseTestBurn = {
      running: false,
      matrixBusy: false,
      matrixId: "",
      matrixPreview: null,
      matrixTestType: "card",
      matrixMode: "raster",
      matrixRows: 5,
      matrixCols: 5,
      matrixIntervalCount: 9,
      matrixLabels: true,
      laserClass: "diode_low",
      estimate: null,
      stale: false,
      matrixStatus: "",
      matrixStatusKind: "",
      matrixSendState: null,
      savingCell: false,
      changeMatrixMode: () => {},
      setMatrixTestType: () => {},
      setLaserClass: () => {},
      clearReadyStatus: () => {},
    };
    const fakeMachine = { connected: false, registeredMachine: null, target: "", limits: { x_travel_mm: 100, y_travel_mm: 100 } };
    const cardSheetHtml = renderToStaticMarkup(
      React.createElement(TestBurnSheet, {
        open: true,
        initialMode: "card",
        material: "椴木",
        thickness: "3",
        connectionStatus: { connected: false },
        library: {
          ready: true,
          loaded: true,
          error: "",
          readOnly: false,
          materials: { 椴木: { thicknesses: { 3: { engrave: { raster: {} } } } } },
        },
        machine: fakeMachine,
        testBurn: baseTestBurn,
      }),
    );
    assert.match(cardSheetHtml, /data-testid="test-burn-laser-class"/, "综合测试卡保留激光头功率档选择");
    assert.match(cardSheetHtml, /先连接雕刻机/, "未连接时试刻弹层明确引导连接雕刻机");

    const emptyLibSheetHtml = renderToStaticMarkup(
      React.createElement(TestBurnSheet, {
        open: true,
        initialMode: "card",
        connectionStatus: { connected: false },
        library: { ready: true, loaded: true, error: "", readOnly: false, materials: {} },
        machine: fakeMachine,
        testBurn: baseTestBurn,
        onRequestAddMaterial: () => {},
      }),
    );
    assert.match(emptyLibSheetHtml, /data-testid="test-burn-library-empty"[\s\S]*?还没有材料/);
    assert.match(emptyLibSheetHtml, /data-testid="test-burn-add-material-btn"[\s\S]*?添加一种材料/);
    assert.match(emptyLibSheetHtml, /data-testid="test-burn-empty-read-btn"[\s\S]*?读以前刻过的卡/);
    assert.doesNotMatch(emptyLibSheetHtml, /data-testid="test-burn-start-btn"/, "空材料库不显示开始试刻按钮");

    const errorLibSheetHtml = renderToStaticMarkup(
      React.createElement(TestBurnSheet, {
        open: true,
        initialMode: "card",
        connectionStatus: { connected: false },
        library: { ready: false, loaded: true, error: "读取超时", readOnly: false, materials: {} },
        machine: fakeMachine,
        testBurn: baseTestBurn,
      }),
    );
    assert.match(errorLibSheetHtml, /data-testid="test-burn-library-error"[\s\S]*?读取超时/);
    assert.match(errorLibSheetHtml, /data-testid="test-burn-library-retry"[\s\S]*?重试/);
    assert.match(errorLibSheetHtml, /data-testid="test-burn-error-read-btn"[\s\S]*?读以前刻过的卡/);
    assert.doesNotMatch(errorLibSheetHtml, /data-testid="test-burn-start-btn"/, "材料库读取失败不显示开始试刻按钮");

    const useTestBurnSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/useTestBurn.js"), "utf8");
    const testBurnSheetSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/TestBurnSheet.jsx"), "utf8");
    assert.match(useTestBurnSrc, /action:\s*"set_laser_class"/, "useTestBurn 保留激光器功率档写回机器名册能力");
    assert.doesNotMatch(testBurnSheetSrc, /\/api\/material-lab\/send|\/api\/workflow/, "TestBurnSheet 视图层不得绕过确认直接发送出光");

    // 3c) 跳转意图被材料实验室挂载读取一次后立即清除，下次进入恢复默认参数网格
    const prevSession = globalThis.sessionStorage;
    const sessionMem = new Map();
    globalThis.sessionStorage = {
      getItem: (k) => (sessionMem.has(k) ? sessionMem.get(k) : null),
      setItem: (k, v) => sessionMem.set(k, String(v)),
      removeItem: (k) => sessionMem.delete(k),
    };
    try {
      requestMaterialLabIntent({ testType: "card", laserClass: "co2" });
      const first = createInitialLabMatrixState(takeMaterialLabIntent());
      assert.equal(first.matrixTestType, "card");
      assert.equal(first.matrixLaserClass, "co2");
      assert.equal(takeMaterialLabIntent(), null, "试刻只消耗一次跳转意图");
      const second = createInitialLabMatrixState(takeMaterialLabIntent());
      assert.equal(second.matrixTestType, "matrix");
      assert.equal(second.initialIntent, null);
    } finally {
      globalThis.sessionStorage = prevSession;
    }

    // 3d) 综合测试卡预览说明写清尺寸与三部分内容
    const preview = {
          test_type: "card",
          laser_class: "diode_high",
          material: "椴木",
          thickness_mm: 3,
          width_mm: 81,
          height_mm: 84,
          columns: 5,
          cell_count: 25,
          x_axis: "power",
          y_axis: "speed",
          cells: [],
          card_layout: { width_mm: 81, height_mm: 84, gray_strip: { steps: new Array(10).fill(0) } },
    };
    const cardGridHtml = renderToStaticMarkup(
      React.createElement(TestBurnBoard, {
        preview,
        cols: 5,
      }),
    );
    assert.match(cardGridHtml, /data-testid="test-burn-dims-meta"/);
    assert.match(cardGridHtml, /81 × 84 mm/);
    assert.equal((cardGridHtml.match(/data-testid="test-burn-cell"/g) || []).length, 25);

    // 4) 设备连接面板只保留结果与「去机器体检测一下」入口，不再内置测量逻辑
    const modalHtml = renderToStaticMarkup(
      React.createElement(DeviceConnectionModal, {
        visible: true,
        onClose: () => {},
        onNavigate: () => {},
        connectionStatus: { connected: true, targetKey: "network:192.168.1.10:23" },
      }),
    );
    assert.match(modalHtml, /id="conn-link-check"/);
    assert.match(modalHtml, /id="conn-link-check-result"[^>]*>还没测过</);
    assert.match(modalHtml, /id="conn-link-check-goto"[\s\S]*?去机器体检测一下/);
    assert.doesNotMatch(modalHtml, /id="conn-link-check-btn"/);

    const modalSrc = readFileSync(path.join(FRONTEND_ROOT, "src/app/DeviceConnectionModal.jsx"), "utf8");
    assert.doesNotMatch(modalSrc, /postJson\([^)]*\/api\/device\/link-check/);
    assert.doesNotMatch(modalSrc, /conn-link-check-btn/);

    // 5) 旧地址 /ai 跳转到新「设置 › 高级」（承接 AI 中心与通信体检）
    const aiRoute = resolveRoute("/ai", { voiceEnabled: false, cameraEnabled: false });
    assert.equal(aiRoute.redirect, "/settings/advanced");
    assert.equal(aiRoute.page, "settings-advanced");
  } finally {
    globalThis.localStorage = prevStorage;
  }
});

test("A2-5：linkCheckTarget 与记录匹配遵循统一规范化规则（剥 \\\\.\\、大写 COMn、保留 Unix 大小写、网络小写）", () => {
  assert.equal(
    linkCheckTarget({ connection_mode: "serial", port: "\\\\.\\com10", baudrate: 115200 }),
    "COM10@115200",
  );
  assert.equal(
    linkCheckTarget({ connection_mode: "serial", port: "com3", baudrate: 115200 }),
    "COM3@115200",
  );
  assert.equal(
    linkCheckTarget({ connection_mode: "serial", port: "/dev/cu.usbserial-AbC", baudrate: 115200 }),
    "/dev/cu.usbserial-AbC@115200",
  );
  assert.equal(
    linkCheckTarget({ connection_mode: "network", network_host: "[FE80::1]", network_telnet_port: 23 }),
    "[fe80::1]:23",
  );
  assert.equal(
    linkCheckTarget({ connection_mode: "network", network_host: "FluidNC.LOCAL", network_telnet_port: 23 }),
    "fluidnc.local:23",
  );

  const linkStatus = {
    targets: [
      { target: "COM10@115200", lines_per_sec: 700 },
      { target: "/dev/ttyA@115200", lines_per_sec: 500 },
      { target: "fluidnc.local:23", lines_per_sec: 900 },
    ],
  };
  assert.equal(findLinkCapacity(linkStatus, "\\\\.\\com10@115200")?.lines_per_sec, 700);
  assert.equal(findLinkCapacity(linkStatus, "FluidNC.LOCAL:23")?.lines_per_sec, 900);
  assert.equal(
    findLinkCapacity(linkStatus, "/dev/ttya@115200"),
    null,
    "Unix 串口路径区分大小写，不得把 /dev/ttya 误匹配到 /dev/ttyA",
  );

  const machines = {
    machines: [
      {
        id: "m-win",
        display_name: "Win-COM10",
        addresses: [{ target: "COM10@115200", kind: "serial", last_seen_at: 100 }],
      },
      {
        id: "m-unix",
        display_name: "Unix-ttyA",
        addresses: [{ target: "/dev/ttyA@115200", kind: "serial", last_seen_at: 100 }],
      },
    ],
  };
  assert.equal(findRegisteredMachine(machines, "\\\\.\\com10@115200")?.id, "m-win");
  assert.equal(findRegisteredMachine(machines, "/dev/ttya@115200"), null);
});
