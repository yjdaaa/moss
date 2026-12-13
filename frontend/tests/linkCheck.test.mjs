import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";
import { findLinkCapacity, linkCapacityText, linkCheckBody, linkCheckTarget } from "../src/linkCheck.js";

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
    assert.doesNotMatch(connectedHtml, /id="ai-link-check-btn"[^>]*disabled=""/);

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
