import test from "node:test";
import assert from "node:assert/strict";
import { mcpPillState, MCP_PILL_STATES, topVoicePills } from "../src/state/mcpStatus.js";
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

test("n247：语音中心不再重复显示服务 / 小智 / 雕刻机胶囊，状态只看全局顶栏；顶栏小智胶囊提示按实际去向写", () => {
  const main = readFileSync(new URL("../src/main.jsx", import.meta.url), "utf8");
  assert.match(main, /mcpClickHint=\{voiceEnabled \? "点击打开语音中心" : "点击打开偏好设置"\}/);
  const voicePageUse = main.match(/<VoicePage[\s\S]*?\/>/)?.[0] ?? "";
  assert.ok(voicePageUse, "main.jsx 仍渲染 VoicePage");
  assert.doesNotMatch(voicePageUse, /laserPillStatus|connectionStatus/, "不再把雕刻机状态传进语音中心重复显示");
  const voicePage = readFileSync(new URL("../src/pages/VoicePage.jsx", import.meta.url), "utf8");
  assert.doesNotMatch(voicePage, /hardwarePillView|voice-status-|status-pill/);
});

test("语音中心状态舱：检测中、读取失败、已确认停止分开说，不把未知说成未启动", async () => {
  const { mossEyeTwinView } = await import("../src/voiceState.js");
  const { ssrLoadModule } = await import("./_viteSsr.mjs");
  const { createElement } = await import("react");
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { MossVoiceTwin } = await ssrLoadModule("/src/components/MossVoiceTwin.jsx");
  const cases = [
    ["检测中", { builtinStatus: null }, "loading", "检测中…", /正在检测内置服务状态/],
    ["读取失败", { builtinStatus: null, builtinError: "IPC 超时" }, "error", "读取状态失败", /读取内置服务状态失败/],
    ["停着时刷新失败", { builtinStatus: { running: false, poll_error: "IPC 超时" } }, "error", "读取状态失败", /读取内置服务状态失败/],
    ["已确认停止", { builtinStatus: { running: false } }, "stopped", "服务未启", /内置服务未启动/],
  ];
  for (const [name, props, serviceState, badge, headline] of cases) {
    const view = mossEyeTwinView({ mode: "builtin", ...props });
    assert.equal(view.serviceState, serviceState, name);
    assert.match(view.headline, headline, name);
    const html = renderToStaticMarkup(createElement(MossVoiceTwin, { mode: "builtin", ...props }));
    assert.match(html, new RegExp(`<b>${badge}</b>`), name);
    if (serviceState !== "stopped") assert.doesNotMatch(html + JSON.stringify(view), /未启|未运行/, name);
  }
  assert.match(mossEyeTwinView({ mode: "builtin", builtinError: "IPC 超时" }).subline, /IPC 超时/, "失败时给出原因");
  assert.equal(mossEyeTwinView({ mode: "builtin", builtinStatus: { running: true, poll_error: "x" } }).serviceState, "running");
  const voicePage = readFileSync(new URL("../src/pages/VoicePage.jsx", import.meta.url), "utf8");
  assert.match(voicePage, /<MossVoiceTwin[\s\S]*?builtinError=\{builtin\.status\?\.error \|\| ""\}/, "页面把读取失败传给状态舱");
});
