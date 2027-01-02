import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import React, { useEffect, useState } from "react";
import { Button, CardBlock, Field, Group, Row, Switch, Warn } from "../../ui/index.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import {
  endpointLabel, endpointView, extraEndpointError, groupedTools, identityView, settingsGroupDirty,
  SETTINGS_GROUPS, savedNoteText, settingsGroupPayload, settingsSaveEffect, toolStatText, toolSwitchPayload, voiceErrorText,
} from "../../shared/voice/voiceState.js";
import { useVoiceRuntime } from "./VoiceRuntimeProvider.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";

export function ModePage({ go }) {
  const { mode, busy, switchMode } = useVoiceRuntime();
  return <Group note="切换后请重启小智。官方方式下要用官方的 OTA 地址。">
    <Row id="voice-mode-builtin" title="自己电脑上的 MOSS" subtitle="能换声音、换模型，也能在本机识别录音"
      selected={mode === "builtin"} disabled={Boolean(busy)} onClick={() => switchMode("builtin")} />
    <Row id="voice-mode-official" title="小智官方" subtitle="用官方的账号和声音，MOSS 帮它刻东西"
      selected={mode === "official"} chevron onClick={() => go("mode/off")} />
  </Group>;
}

function useGroupSave(group) {
  const { form, baseline, changeSetting, busy, setBusy, settingsSaved } = useVoiceRuntime();
  const [result, setResult] = useState(null);
  const dirty = settingsGroupDirty(group, form, baseline);
  useVoiceLeaveGuard(dirty && "更改还没有保存。");
  const save = async () => {
    setBusy(group);
    try {
      const next = await voiceApi.saveSettings(settingsGroupPayload(group, form));
      settingsSaved(group, next);
      setResult({ text: savedNoteText(SETTINGS_GROUPS[group].title, settingsSaveEffect(group, Boolean(next.reconnected))) });
      return true;
    } catch (error) {
      setResult({ error: true, text: voiceErrorText(error) });
      return false;
    } finally {
      setBusy("");
    }
  };
  const field = (key, label, id) => <Field key={key} id={id} label={label} value={form[key]} disabled={Boolean(busy)}
    type={group === "official" ? "password" : "text"} autoComplete="off" inputMode={group === "official" ? "url" : "numeric"}
    onChange={(value) => { setResult(null); changeSetting(key, value); }} />;
  return { field, dirty, save, result, busy: Boolean(busy) };
}

function Endpoints() {
  const { status, run, busy } = useVoiceRuntime();
  const [extra, setExtra] = useState("");
  const [error, setError] = useState("");
  useVoiceLeaveGuard(extra.trim() && "附加接入点还没添加。");
  useEffect(() => {
    const clear = () => setExtra("");
    const tray = listenWindowHidden(clear);
    const hide = () => { if (document.hidden) clear(); };
    document.addEventListener("visibilitychange", hide);
    return () => {
      tray.stop();
      document.removeEventListener("visibilitychange", hide);
    };
  }, []);
  const endpoints = status.mcp?.endpoints || [];
  const max = status.mcp?.max_extra_endpoints ?? 4;
  const add = async () => {
    const invalid = extraEndpointError(extra, endpoints, max);
    setError(invalid);
    if (!invalid && await run("添加接入点", () => voiceApi.saveSettings({ add_extra_mcp_endpoint: extra.trim() }))) setExtra("");
  };
  const remove = async (item) => {
    if (await showConfirm(`删除${endpointLabel(item.id)}（${item.endpoint}）？MOSS 会断开它并不再连接。`,
      { title: "删除接入点", danger: true, defaultFocus: "cancel", confirmText: "删除" })) {
      await run("删除接入点", () => voiceApi.saveSettings({ remove_extra_mcp_endpoint: item.id }));
    }
  };
  return <Group label={`接入点 · ${endpoints.filter((item) => item.connected).length} / ${endpoints.length} 已连接`}>
    {endpoints.map((item) => {
      const view = endpointView(item);
      const identity = identityView(item.identity);
      const when = item.connected && item.connected_at ? new Date(item.connected_at * 1000).toLocaleString() : "";
      return <Row key={item.id} id={`voice-endpoint-${item.id}`} title={endpointLabel(item.id)} value={view.text}
        subtitle={[item.endpoint, identity.text, identity.expired && "已过期", view.detail, when].filter(Boolean).join(" · ")}
        trailing={item.id !== "primary" && <Button disabled={Boolean(busy)} onClick={() => remove(item)}>删除</Button>} />;
    })}
    <CardBlock className="m-voice-card-form">
      <Field id="voice-extra-endpoint" label={`添加附加接入点（最多 ${max} 个）`} type="password" value={extra} autoComplete="off" onChange={setExtra} />
      {error && <Warn>{error}</Warn>}
      <div><Button size="sm" variant="sec" id="voice-extra-endpoint-add" disabled={Boolean(busy) || !extra.trim()} onClick={add}>添加并连接</Button></div>
    </CardBlock>
  </Group>;
}

export function OfficialPage() {
  const { mode, status, switchMode } = useVoiceRuntime();
  const { field, dirty, busy, save, result } = useGroupSave("official");
  const [stopped, setStopped] = useState(false);
  const [editing, setEditing] = useState(false);
  const official = mode === "official";
  const configured = status.settings?.official_mcp_endpoint || status.settings?.official_mcp_endpoint_set;
  const apply = async () => {
    setStopped(false);
    if (dirty && !(await save())) return;
    if (!official && !(await switchMode("official"))) setStopped(true);
  };
  return <>
    <Group note="在小智官方控制台打开智能体，复制 MCP 接入点。切换后要把小智的 OTA 地址改回官方服务器。">
      {!official && <Row title="当前接入点" subtitle={status.settings?.official_mcp_endpoint || "未设置"} />}
      <CardBlock className="m-voice-card-form">
        {official && configured && !editing && !dirty ? (
          <Button size="sm" onClick={() => setEditing(true)}>更换主接入点</Button>
        ) : <>
          {field("official_mcp_endpoint", "粘贴官方接入点（wss://）", "voice-official-endpoint")}
          <div><Button size="sm" variant="pri" id="voice-settings-save-official" disabled={busy || (!dirty && (official || !configured))}
            onClick={apply}>{official ? "保存" : dirty ? "保存并切过去" : "切到小智官方"}</Button></div>
        </>}
        {result && <p role={result.error ? "alert" : "status"}>{result.error ? result.text : official ? result.text : "接入点已保存。"}</p>}
        {stopped && !official && <Warn>没有切换运行方式，仍由 MOSS 回答。</Warn>}
      </CardBlock>
    </Group>
    {official && <Endpoints />}
  </>;
}

function StrictSettings() {
  const { status, toggleStrict, busy } = useVoiceRuntime();
  const enabled = status.strict?.enabled;
  return <Group note="严格模式下，小智、局域网或网关请求机器移动或出光，每次都需要在电脑上批准。急停、取消和降低倍率不受影响。">
    <Row title="严格模式" subtitle={enabled == null ? "读不到当前状态" : enabled ? "每次在电脑上批准" : "运动和出光可能无需桌面批准"}
      trailing={<Switch id="voice-strict-state" label="严格模式" checked={enabled === true} disabled={enabled == null || Boolean(busy)} onChange={toggleStrict} />} />
  </Group>;
}

export function ToolsPage({ section }) {
  useEffect(() => {
    if (section === "tools/strict") document.getElementById("voice-strict-state")?.scrollIntoView({ block: "center" });
  }, [section]);
  const { status, mode, busy, run } = useVoiceRuntime();
  const tools = status.mcp?.tools || [];
  const strict = status.strict?.enabled;
  const groups = groupedTools(tools, { hideDesktop: mode === "builtin" || strict !== false, hideBuiltinOnly: mode !== "builtin" });
  return <>
    <StrictSettings />
    {groups.map((group) => <Group label={group.title} key={group.id}>
      {group.tools.map((tool) => <Row key={tool.name} data-tool={tool.name} title={tool.label}
        subtitle={[tool.summary, toolStatText(tool)].filter(Boolean).join(" · ")}
        trailing={<Switch id={`voice-tool-${tool.name}`} label={tool.label} checked={tool.enabled !== false}
          disabled={Boolean(busy) || tool.can_disable === false || tool.name === "laser_safe_action_tool"}
          onChange={(on) => run("切换工具", () => voiceApi.saveSettings({ disabled_tools: toolSwitchPayload(tools, tool.name, on) }))} />} />)}
    </Group>)}
    {!groups.length && <p role="status">暂时没有读到工具清单。</p>}
  </>;
}

function Ports({ group }) {
  const { form, changeSetting } = useVoiceRuntime();
  const { field, save, busy, dirty, result } = useGroupSave(group);
  const mqtt = group === "builtinMqtt";
  return <Group label={mqtt ? "常连模式" : "内置服务端口"} note={mqtt ? "还在试验。保存后重启内置服务和小智。" : "保存后重启内置服务生效。"}>
    {mqtt && <Row title="一直在线" subtitle="小智开机就连接，不叫它也能调音量"
      trailing={<Switch id="voice-builtin-mqtt-enabled" label="一直在线" checked={form.builtin_mqtt_enabled === "true"}
        disabled={busy} onChange={(on) => changeSetting("builtin_mqtt_enabled", String(on))} />} />}
    <CardBlock className="m-voice-card-form">
      {mqtt ? (dirty || form.builtin_mqtt_enabled === "true") && <>
        {field("builtin_mqtt_port", "MQTT 端口（不能用 8883）", "voice-builtin-mqtt-port")}
        {field("builtin_udp_port", "语音 UDP 端口", "voice-builtin-udp-port")}
      </> : <>
        {field("builtin_ws_port", "小智连电脑的端口", "voice-builtin-ws-port")}
        {field("builtin_http_port", "小智取地址的端口", "voice-builtin-http-port")}
      </>}
      <div><Button size="sm" variant={dirty ? "pri" : "sec"} id={`voice-settings-save-${group}`} disabled={!dirty || busy} onClick={save}>保存{mqtt ? "常连设置" : "端口"}</Button></div>
      {result && <p role={result.error ? "alert" : "status"}>{result.text}</p>}
    </CardBlock>
  </Group>;
}

export function AdvancedPage({ go, onNavigate }) {
  const { mode } = useVoiceRuntime();
  return <>
    {mode === "builtin" && <><Ports group="builtinPorts" /><Ports group="builtinMqtt" /></>}
    <Group>
      <Row title="外部工具和本机代理" chevron onClick={() => go("adv/developer")} />
      <Row title="联调和回归录音" subtitle="在设置的高级页中查看" chevron onClick={() => onNavigate("/settings/advanced")} />
    </Group>
  </>;
}
