import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";
import {
  findLinkCapacity,
  findRegisteredMachine,
  formatLinkHistoryTime,
  linkCapacityText,
  linkCheckBody,
  linkCheckTarget,
  linkHistoryText,
  linkMachineName,
} from "../src/linkCheck.js";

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

  const server = await createServer({
    root: FRONTEND_ROOT,
    logLevel: "error",
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    const { MachineCheckupCard } = await server.ssrLoadModule("/src/components/ai/MachineCheckupCard.jsx");
    const { AiCenterPage } = await server.ssrLoadModule("/src/pages/AiCenterPage.jsx");
    const { DeviceConnectionModal } = await server.ssrLoadModule("/src/components/DeviceConnectionModal.jsx");
    const { Navbar } = await server.ssrLoadModule("/src/components/Navbar.jsx");

    // 1) 未连接时显示提示与连接设备按钮
    const disconnectedHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: false },
        onOpenConnection: () => {},
      }),
    );
    assert.match(disconnectedHtml, /id="ai-link-check"/);
    assert.match(disconnectedHtml, /id="ai-link-check-result"[^>]*>先连接雕刻机再体检</);
    assert.match(disconnectedHtml, /id="ai-link-check-connect"[\s\S]*?连接设备/);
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
    assert.match(connectedHtml, />192\.168\.1\.10:23</);
    assert.doesNotMatch(connectedHtml, /id="ai-link-check-history"/);
    assert.doesNotMatch(connectedHtml, /id="ai-link-check-btn"[^>]*disabled=""/);

    // 已连接且带已登记机器名时，标题旁显示机器名并用 title 保留连接描述
    const namedHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: {
          connected: true,
          targetKey: "network:192.168.1.10:23",
          machine: { id: "m-1", display_name: "Studio-3020", kind: "network" },
        },
        hasActiveJob: false,
      }),
    );
    assert.match(namedHtml, /title="192\.168\.1\.10:23"[^>]*>Studio-3020</);

    const cardSrc = readFileSync(path.join(FRONTEND_ROOT, "src/components/ai/MachineCheckupCard.jsx"), "utf8");
    assert.match(cardSrc, /id="ai-link-check-history"/);

    const busyHtml = renderToStaticMarkup(
      React.createElement(MachineCheckupCard, {
        connectionStatus: { connected: true, targetKey: "network:192.168.1.10:23" },
        hasActiveJob: true,
      }),
    );
    assert.match(busyHtml, /id="ai-link-check-btn"[^>]*disabled=""/);

    // 3) AI 中心页包含顶行说明与 ai-tuning / ai-testing 两个分组；非桌面端只显示激光雕刻机测试子块
    const webAiPageHtml = renderToStaticMarkup(
      React.createElement(AiCenterPage, {
        voiceEnabled: false,
        voiceMode: null,
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
        onOpenConnection: () => {},
      }),
    );
    assert.match(webAiPageHtml, /AI 中心集中放 AI 调机与测试相关功能，激光与语音都在这里。/);
    assert.match(webAiPageHtml, /id="voice-group-ai-tuning"/);
    assert.match(webAiPageHtml, /id="voice-group-ai-testing"/);
    assert.match(webAiPageHtml, /id="ai-link-check"/);
    assert.match(webAiPageHtml, /id="voice-group-ai-bench-hub"/);
    assert.match(webAiPageHtml, /id="voice-laser-bench-box"/);
    assert.doesNotMatch(webAiPageHtml, /voice-ai-bench-checklist|voice-debug-inject-switch/);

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

    const modalSrc = readFileSync(path.join(FRONTEND_ROOT, "src/components/DeviceConnectionModal.jsx"), "utf8");
    assert.doesNotMatch(modalSrc, /postJson\([^)]*\/api\/device\/link-check/);
    assert.doesNotMatch(modalSrc, /conn-link-check-btn/);

    // 5) 顶栏 /ai 标题为「AI 中心」
    const navAiHtml = renderToStaticMarkup(
      React.createElement(Navbar, {
        currentPath: "/ai",
        onNavigate: () => {},
        connectionStatus: { connected: false },
      }),
    );
    assert.match(navAiHtml, /<h1[^>]*>AI 中心<\/h1>/);
  } finally {
    globalThis.localStorage = prevStorage;
    await server.close();
  }
});
