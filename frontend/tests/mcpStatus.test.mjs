import test from "node:test";
import assert from "node:assert/strict";
import { mcpPillState, MCP_PILL_STATES } from "../src/state/mcpStatus.js";
import { readFileSync } from "node:fs";

test("A-73: 小智胶囊四种状态只按真实字段判定", () => {
  assert.equal(mcpPillState(null).key, "unconfigured");
  assert.equal(mcpPillState({ configured: false, connected: true }).key, "unconfigured");
  assert.equal(mcpPillState({ configured: true }).key, "disconnected");
  assert.equal(mcpPillState({ configured: true, connected: false }).key, "disconnected");
  assert.equal(mcpPillState({ configured: true, connected: "yes" }).key, "disconnected");
  assert.equal(mcpPillState({ configured: true, connected: true }, { mode: "official", device_sessions: null }).key, "connected");
  // 官方链路无法得知设备会话：连上即已连接，不臆断为“等待设备”
  assert.equal(mcpPillState({ configured: true, connected: true }, { mode: "official", device_sessions: 0 }).key, "connected");
  // 2026-11-17 删除自建链路：遗留的 self_hosted 按官方链路判定
  assert.equal(mcpPillState({ configured: true, connected: true }, { mode: "self_hosted", device_sessions: 0 }).key, "connected");
  assert.deepEqual(MCP_PILL_STATES, ["unconfigured", "disconnected", "waiting_device", "connected"]);
});

test("NV5: 内置链路只看内置服务上报的设备会话数，与小智桥无关", () => {
  const builtin = (sessions) => ({ mode: "builtin", device_sessions: sessions });
  assert.equal(mcpPillState({ configured: false }, builtin(null)).key, "disconnected", "服务未运行");
  assert.equal(mcpPillState({ configured: true, connected: true }, builtin(0)).key, "waiting_device");
  assert.equal(mcpPillState({ configured: false }, builtin(1)).key, "connected", "未配置官方接入点也不影响");
  assert.equal(mcpPillState(null, builtin(2)).text, "小智 · 内置 · 已连接");
});

test("A-73: 文案标注官方或内置链路", () => {
  assert.equal(mcpPillState({ configured: true, connected: true }).text, "小智 · 官方 · 已连接");
  assert.equal(mcpPillState({ configured: true, connected: false }, { mode: "self_hosted" }).text, "小智 · 官方 · 未连接");
  assert.equal(mcpPillState({ configured: false }).text, "小智 · 未配置");
});

test("n247：语音中心不再重复显示服务 / 小智 / 雕刻机胶囊，AppShell 也不把雕刻机状态传进语音中心", () => {
  const shell = readFileSync(new URL("../src/app/AppShell.jsx", import.meta.url), "utf8");
  const voicePageUse = shell.match(/<VoicePage[\s\S]*?\/>/)?.[0] ?? "";
  assert.ok(voicePageUse, "AppShell.jsx 仍渲染 VoicePage");
  assert.doesNotMatch(voicePageUse, /laserPillStatus|connectionStatus/, "不再把雕刻机状态传进语音中心重复显示");
  const voicePage = readFileSync(new URL("../src/pages/VoicePage.jsx", import.meta.url), "utf8");
  assert.doesNotMatch(voicePage, /hardwarePillView|voice-status-|status-pill/);
});

test("语音中心状态舱：检测中、读取失败、已确认停止分开说，不把未知说成未启动", async () => {
  const { mossEyeTwinView } = await import("../src/shared/voice/voiceState.js");
  const cases = [
    ["检测中", { builtinStatus: null }, "loading", "检测中", /正在检测内置服务状态/],
    ["读取失败", { builtinStatus: null, builtinError: "IPC 超时" }, "error", "读取失败", /读取内置服务状态失败/],
    ["停着时刷新失败", { builtinStatus: { running: false, poll_error: "IPC 超时" } }, "error", "读取失败", /读取内置服务状态失败/],
    ["已确认停止", { builtinStatus: { running: false } }, "stopped", "未运行", /内置服务未启动/],
  ];
  for (const [name, props, serviceState, progress, headline] of cases) {
    const view = mossEyeTwinView({ mode: "builtin", ...props });
    assert.equal(view.serviceState, serviceState, name);
    assert.equal(view.metrics.find(({ label }) => label === "播报/路由").value, progress, name);
    assert.match(view.headline, headline, name);
    if (serviceState !== "stopped") assert.doesNotMatch(JSON.stringify(view), /未启|未运行/, name);
  }
  assert.match(mossEyeTwinView({ mode: "builtin", builtinError: "IPC 超时" }).subline, /IPC 超时/, "失败时给出原因");
  assert.equal(mossEyeTwinView({ mode: "builtin", builtinStatus: { running: true, poll_error: "x" } }).serviceState, "running");
  const voicePage = readFileSync(new URL("../src/features/voice/VoiceHome.jsx", import.meta.url), "utf8");
  assert.match(voicePage, /mossEyeTwinView\(\{.*builtinError: data\?\.error \|\| ""/, "页面把读取失败传给状态舱");
});
