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
    const { TestCardCard } = await server.ssrLoadModule("/src/features/materials/TestCardCard.jsx");
    const { AiCenterPage } = await server.ssrLoadModule("/src/pages/AiCenterPage.jsx");
    const { MaterialLabPage } = await server.ssrLoadModule("/src/pages/MaterialLabPage.jsx");
    const { LabMatrixGrid } = await server.ssrLoadModule("/src/features/materials/lab/LabMatrixGrid.jsx");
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
    assert.doesNotMatch(connectedHtml, /id="ai-link-check-btn"[^>]*disabled=""/);

    const cardSrc = readFileSync(path.join(FRONTEND_ROOT, "src/shared/ai/components/MachineCheckupCard.jsx"), "utf8");
    assert.match(cardSrc, /id="ai-link-check-history"/);

    const busyHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: true, targetKey: "network:192.168.1.10:23" },
        hasActiveJob: true,
      }),
    );
    assert.match(busyHtml, /id="ai-link-check-btn"[^>]*disabled=""/);

    // 3) AI 中心页包含 ai-tuning / ai-testing 两个分组；AI 调机顶部统一展示连接状态与唯一连接入口，无重复按钮
    const webAiPageHtml = renderToStaticMarkup(
      React.createElement(AiCenterPage, {
        voiceEnabled: false,
        voiceMode: null,
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
        onOpenConnection: () => {},
      }),
    );
    assert.doesNotMatch(webAiPageHtml, /ai-center-lead|AI 中心集中放/, "不放介绍空话（r136）");
    assert.equal((webAiPageHtml.match(/>连接设备</g) || []).length, 1, "整页只留一个连接设备按钮");
    assert.equal((webAiPageHtml.match(/>未连接</g) || []).length, 1, "整页只有一处未连接状态");
    assert.match(webAiPageHtml, /id="voice-group-ai-tuning"/);
    assert.match(webAiPageHtml, /id="voice-group-ai-testing"/);
    assert.match(webAiPageHtml, /id="ai-tuning-connection-bar"/);
    assert.match(webAiPageHtml, /id="ai-tuning-machine"[^>]*>未连接</);
    assert.match(webAiPageHtml, /id="ai-tuning-connect"[\s\S]*?连接设备/);
    assert.match(webAiPageHtml, /id="ai-link-check"/);
    assert.match(webAiPageHtml, /id="ai-test-card"/);
    assert.match(webAiPageHtml, /id="ai-laser-class"/);
    assert.match(webAiPageHtml, /id="ai-test-card-open"[\s\S]*?去材料实验室生成并烧制/);
    const tuningSlice = webAiPageHtml.slice(
      webAiPageHtml.indexOf('id="voice-group-ai-tuning"'),
      webAiPageHtml.indexOf('id="voice-group-ai-testing"'),
    );
    assert.equal((tuningSlice.match(/>连接设备</g) || []).length, 1, "AI 调机分组内只能有 1 个连接设备按钮");
    assert.equal((tuningSlice.match(/>未连接</g) || []).length, 1, "AI 调机分组内只能有 1 枚未连接徽章");
    assert.equal((tuningSlice.match(/去材料实验室生成并烧制/g) || []).length, 1, "AI 调机分组内只能有 1 个去材料实验室生成并烧制按钮");
    assert.ok(
      webAiPageHtml.indexOf('id="ai-tuning-connection-bar"') < webAiPageHtml.indexOf('id="ai-link-check"'),
      "统一连接状态栏必须位于 AI 调机顶部",
    );
    assert.ok(
      webAiPageHtml.indexOf('id="ai-link-check"') < webAiPageHtml.indexOf('id="ai-test-card"'),
      "综合测试卡卡片必须排在机器体检卡下面（同一分组）",
    );
    // 2026-12-23：联调内容直接平铺在「AI 测试与验收」内，不再套第二层分组框与重复标题；状态摘要显示在外层组头
    assert.doesNotMatch(webAiPageHtml, /id="voice-group-ai-bench-hub"|AI 联调与测试/);
    assert.match(webAiPageHtml, /id="voice-group-ai-testing"[\s\S]*?voice-group-summary">激光雕刻机测试 · 空跑关闭<[\s\S]*?id="voice-ai-bench-card"/);
    assert.match(webAiPageHtml, /id="voice-laser-bench-box"/);
    assert.doesNotMatch(webAiPageHtml, /voice-ai-bench-checklist|voice-debug-inject-switch/);

    // 已连接且带已登记机器名时，AI 调机顶部状态栏显示机器名并用 title 保留连接描述，且隐藏连接设备按钮
    const webAiConnectedHtml = renderToStaticMarkup(
      React.createElement(AiCenterPage, {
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

    // 3b) 综合测试卡卡片不含重复机器徽章与连接按钮，保留激光器选择、跳转主按钮与源码安全守卫
    const cardDisconnectedHtml = renderToStaticMarkup(
      React.createElement(TestCardCard, {
        connectionStatus: { connected: false },
        onNavigate: () => {},
      }),
    );
    assert.doesNotMatch(cardDisconnectedHtml, /id="ai-test-card-machine"|id="ai-test-card-connect"/);
    assert.match(cardDisconnectedHtml, /id="ai-laser-class"/);
    assert.match(cardDisconnectedHtml, /id="ai-test-card-open"/);

    const cardConnectedHtml = renderToStaticMarkup(
      React.createElement(TestCardCard, {
        connectionStatus: {
          connected: true,
          targetKey: "network:192.168.1.10:23",
          machine: { id: "m-1", display_name: "Studio-3020", kind: "network" },
        },
        onNavigate: () => {},
      }),
    );
    assert.doesNotMatch(cardConnectedHtml, /id="ai-test-card-machine"|id="ai-test-card-connect"/);

    const testCardSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/materials/TestCardCard.jsx"), "utf8");
    assert.doesNotMatch(testCardSrc, /\/api\/material-lab\/(?:send|preview)/, "AI 中心综合测试卡卡片不得直接生成或发送出光");
    assert.doesNotMatch(testCardSrc, /\/api\/workflow/, "AI 中心综合测试卡卡片不得直接触发工作流发送");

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
      const firstLabHtml = renderToStaticMarkup(
        React.createElement(MaterialLabPage, {
          onNavigate: () => {},
          connectionStatus: { connected: false },
        }),
      );
      assert.match(firstLabHtml, /<option value="card" selected="">综合测试卡（功率×速度 \+ 灰阶条 \+ 定位标记）<\/option>/);
      assert.match(firstLabHtml, /id="lab-laser-class"/);
      assert.match(firstLabHtml, /<option value="co2" selected="">CO2 激光管<\/option>/);
      assert.equal(takeMaterialLabIntent(), null, "材料实验室读取一次后跳转意图必须清除");

      const secondLabHtml = renderToStaticMarkup(
        React.createElement(MaterialLabPage, {
          onNavigate: () => {},
          connectionStatus: { connected: false },
        }),
      );
      assert.match(secondLabHtml, /<option value="matrix" selected="">参数网格<\/option>/);
      assert.doesNotMatch(secondLabHtml, /id="lab-laser-class"/);
    } finally {
      globalThis.sessionStorage = prevSession;
    }

    // 3d) 综合测试卡预览说明写清尺寸与三部分内容
    const cardGridHtml = renderToStaticMarkup(
      React.createElement(LabMatrixGrid, {
        matrixPreview: {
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
        },
        matrixCols: 5,
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "3",
        selectedCellNum: null,
        handleSaveBestCell: () => {},
        matrixSendState: null,
      }),
    );
    assert.match(cardGridHtml, /id="lab-card-preview-summary"/);
    assert.match(cardGridHtml, /81\.0 × 84\.0 mm/);
    assert.match(cardGridHtml, /二极管 20W 以上/);
    assert.match(cardGridHtml, /10 级抖动灰阶条/);
    assert.match(cardGridHtml, /四角定位标记/);

    // 4) 设备连接面板只保留结果与「去 AI 中心体检」入口，不再内置测量逻辑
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
    assert.match(modalHtml, /id="conn-link-check-goto"[\s\S]*?去 AI 中心体检/);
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
