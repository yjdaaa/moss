import test from "node:test";
import assert from "node:assert/strict";
import { mcpPillState, MCP_PILL_STATES, topVoicePills, voiceServicePillView } from "../src/state/mcpStatus.js";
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

test("r103: 顶栏语音胶囊在内置链路拆成「内置服务」与「小智」两颗独立胶囊，官方链路合并为「官方小智」", () => {
  const stopped = topVoicePills(null, { mode: "builtin", device_sessions: null });
  assert.equal(stopped.length, 2);
  assert.deepEqual(
    stopped.map((p) => ({ id: p.id, text: p.text, tone: p.tone })),
    [
      { id: "nav-builtin-service-status", text: "内置服务 · 未启动", tone: "bad" },
      { id: "nav-mcp-status", text: "小智 · 未连接", tone: "off" },
    ],
  );

  const waiting = topVoicePills(null, { mode: "builtin", device_sessions: 0 });
  assert.deepEqual(
    waiting.map((p) => ({ id: p.id, text: p.text, tone: p.tone })),
    [
      { id: "nav-builtin-service-status", text: "内置服务 · 运行中", tone: "ok" },
      { id: "nav-mcp-status", text: "小智 · 未连接", tone: "warn" },
    ],
  );

  const one = topVoicePills(null, { mode: "builtin", device_sessions: 1 });
  assert.deepEqual(
    one.map((p) => ({ id: p.id, text: p.text, tone: p.tone })),
    [
      { id: "nav-builtin-service-status", text: "内置服务 · 运行中", tone: "ok" },
      { id: "nav-mcp-status", text: "小智 · 已连接", tone: "ok" },
    ],
  );

  const multi = topVoicePills(null, { mode: "builtin", device_sessions: 2 });
  assert.equal(multi[1].text, "小智 · 已连接 (2台)");

  const officialUnconf = topVoicePills({ configured: false }, { mode: "official" });
  assert.equal(officialUnconf.length, 1);
  assert.equal(officialUnconf[0].text, "官方小智 · 未配置");
  assert.equal(officialUnconf[0].tone, "off");

  const officialOff = topVoicePills({ configured: true, connected: false }, { mode: "official" });
  assert.equal(officialOff[0].text, "官方小智 · 未连接");
  assert.equal(officialOff[0].tone, "bad");

  const officialOn = topVoicePills({ configured: true, connected: true }, { mode: "official" });
  assert.equal(officialOn[0].text, "官方小智 · 已连接");
  assert.equal(officialOn[0].tone, "ok");
});

test("语音中心服务胶囊：状态未返回显示检测中、读取失败单独标出，不把未知说成未启动", () => {
  assert.deepEqual(voiceServicePillView({ mode: "builtin", builtinStatus: null }), { text: "内置服务 · 检测中", tone: "off" });
  assert.deepEqual(voiceServicePillView({ mode: "builtin", builtinStatus: null, builtinError: true }), { text: "内置服务 · 状态读取失败", tone: "bad" });
  assert.deepEqual(voiceServicePillView({ mode: "builtin", builtinStatus: { running: false } }), { text: "内置服务 · 未启动", tone: "bad" });
  assert.deepEqual(voiceServicePillView({ mode: "builtin", builtinStatus: { running: true } }), { text: "内置服务 · 运行中", tone: "ok" });
  assert.equal(voiceServicePillView({ mode: "official", bridgeConnected: true }).text, "官方小智 · 已连接");
  assert.equal(voiceServicePillView({ mode: "official", officialConfigured: true }).text, "官方小智 · 未连接");
  assert.equal(voiceServicePillView({ mode: "official" }).text, "官方小智 · 未配置");
});

test("语音中心雕刻机胶囊与顶栏用同一份状态，顶栏小智胶囊提示按实际去向写", () => {
  const main = readFileSync(new URL("../src/main.jsx", import.meta.url), "utf8");
  // 有在途或待确认停机任务时顶栏显示“状态未知”，语音中心不能仍显示“已连接”
  assert.match(main, /<VoicePage[\s\S]*?laserPillStatus=\{topbarConnectionStatus\}/);
  assert.match(main, /mcpClickHint=\{voiceEnabled \? "点击打开语音中心" : "点击打开偏好设置"\}/);
  const voicePage = readFileSync(new URL("../src/pages/VoicePage.jsx", import.meta.url), "utf8");
  assert.match(voicePage, /hardwarePillView\(laserPillStatus \?\? connectionStatus\)/);
});
