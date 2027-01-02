import React, { useState } from "react";
import { Check, RefreshCw, RotateCcw, Send, VolumeX } from "lucide-react";
import { Button, CardBlock, Disclosure, Field, Group, Range, Row, Segmented, Switch, Warn } from "../../ui/index.js";
import { useVoiceDevice } from "./builtin/useVoiceDevice.js";
import { XiaozhiUsbProvisionCard } from "./builtin/XiaozhiUsbProvisionCard.jsx";
import {
  builtinDeviceControlsView, builtinDeviceInfoView, builtinDeviceLivePhaseView, builtinDeviceView,
  deviceBenchBadge, formatPreviewDeliveryNotice,
} from "../../shared/voice/voiceState.js";
import { useVoiceBuiltin } from "./VoiceRuntimeProvider.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";

export function DevicesPage({ go }) {
  const builtin = useVoiceBuiltin();
  const state = useVoiceDevice({ builtin });
  const { status, activeDevices, revokedDevices, sessions, autoAllow, toggleAutoAllow, busy } = state;
  if (!status || status.error) return <Button onClick={builtin.refresh}>重新读取设备</Button>;
  const autoAllowPaused = autoAllow && status.devices?.filter((device) => device.identity_conflict).length >= 64;
  const row = (device) => {
    const view = builtinDeviceView(device);
    const session = sessions.find((s) => s.device_id === device.device_id);
    const bench = deviceBenchBadge(session, status.poll_error);
    const phase = builtinDeviceLivePhaseView(session);
    const last = device.last_seen ? new Date(device.last_seen * 1000).toLocaleString() : "";
    return <Row key={device.device_id} title={view.title} chevron
      subtitle={view.conflictHint || [device.firmware_version && "固件 " + device.firmware_version, bench?.text, !session && last && "上次连接 " + last].filter(Boolean).join(" · ")}
      value={session ? phase?.text || "在线" : view.status === "allowed" ? "离线" : view.text}
      onClick={() => go("hw/one", device.device_id)} />;
  };
  return <>
    {activeDevices.length > 0 && <Group id="voice-builtin-devices" label="我的小智">{activeDevices.map(row)}</Group>}
    <Group note={autoAllowPaused ? "身份冲突记录已满，自动允许已暂停，请逐台手动允许。" : autoAllow ? "以后接入局域网的新小智会自动获得允许。已经撤销的设备仍会被拒绝。" : "允许一次就会记住这台设备。"}>
      <Row title="连接新的小智" subtitle="用 USB 线插上电脑，写好 Wi-Fi"
        chevron onClick={() => go("usb")} />
      <Row title="在小智上填地址" chevron onClick={() => go("ota")} />
      <Row title="新小智连上来先问我" trailing={<Switch label="新小智连上来先问我" id="voice-ask-before-allow"
        disabled={Boolean(busy) || typeof status.local?.settings?.auto_allow_devices !== "boolean"}
        checked={!autoAllow} onChange={(ask) => toggleAutoAllow(!ask)} />} />
    </Group>
    <Group>
      <Row title="屏幕画风" chevron onClick={() => go("face")} />
      <Row title="导入固件和查看记录" chevron onClick={() => go("fw")} />
    </Group>
    {revokedDevices.length > 0 && <Group label="已撤销">{revokedDevices.map(row)}</Group>}
  </>;
}

function DeviceRange({ device, state, controls, field, label }) {
  const id = device.device_id;
  const volume = field === "volume";
  const disabled = !controls.online || !(volume ? controls.canVolume : controls.canBrightness)
    || Boolean(state.busy || state.askingMap[id]);
  const applied = state.appliedControls[id]?.[field];
  const reported = volume ? controls.liveVolumeKnown : controls.liveBrightnessKnown;
  const known = (applied && !(reported && (device.status_json || "") !== applied.statusJson))
    ? applied.value : controls[field + "Known"] ? controls[field] : null;
  const draft = state.controlDrafts[id]?.[field];
  const value = draft ?? known;
  const commit = (next) => {
    if (!disabled && next !== known) void state.sendDeviceControl(device, "set_" + field, { [field]: next }, `${label}已设为 ${next}%`);
  };
  return <CardBlock className="m-voice-card-form">
    <Range step={5} label={label} value={value ?? 0} valueText={value == null ? "未知" : value + "%"} disabled={disabled}
      onChange={(next) => state.setControlDrafts((prev) => ({ ...prev, [id]: { ...prev[id], [field]: next } }))}
      onPointerUp={(e) => commit(Number(e.currentTarget.value))}
      onKeyUp={(e) => { if (/^(Arrow|Page|Home|End)/.test(e.key)) commit(Number(e.currentTarget.value)); }} />
    {draft != null && draft !== known && <div><Button size="sm" variant="pri" disabled={disabled} onClick={() => commit(draft)}>应用</Button></div>}
  </CardBlock>;
}

export function VolumeControl({ device, builtin }) {
  const state = useVoiceDevice({ builtin });
  const [open, setOpen] = useState(false);
  const controls = builtinDeviceControlsView(device, state.sessions?.[0], builtin.status?.device_prefs);
  if (!controls.canVolume || device.status !== "allowed") return null;
  return <>
    <Row title="音量" value={controls.volumeKnown ? controls.volume + "%" : "未知"} chevron aria-expanded={open} onClick={() => setOpen(!open)} />
    {open && <DeviceRange device={device} state={state} controls={controls} field="volume" label="设备音量" />}
    {state.controlNotice?.[device.device_id] && <p role="status">{state.controlNotice[device.device_id]}</p>}
  </>;
}

export function DevicePage({ deviceId: id, go }) {
  const builtin = useVoiceBuiltin();
  const state = useVoiceDevice({ builtin });
  const { status, editing, setEditing, saveName, refreshDeviceInfo, rebootDevice, sendDeviceControl } = state;
  const device = status?.devices?.find((entry) => entry.device_id === id);
  useVoiceLeaveGuard(editing?.id && editing.name !== device?.name && "小智的新名字还没保存。");
  if (!device || status.error) return <Row title="没有读到这台小智" value="重新选择" chevron onClick={() => go("hw")} />;
  const session = state.sessions.find((item) => item.device_id === id);
  const view = builtinDeviceView(device);
  const controls = builtinDeviceControlsView(device, session, status.device_prefs);
  const info = builtinDeviceInfoView(device);
  const bench = deviceBenchBadge(session, status.poll_error);
  const busy = Boolean(state.busy || state.askingMap[id]);
  const offline = !session || busy;
  const inject = state.injectDrafts[id] || "";
  return <>
    <Group>
      <Row title={view.title} subtitle={[view.text, id, session && builtinDeviceLivePhaseView(session)?.text].filter(Boolean).join(" · ")}
        trailing={<Button disabled={busy} onClick={() => setEditing({ id, name: device.name || "" })}>改名</Button>} />
      {editing.id === id && <CardBlock className="m-voice-card-form">
        <Field label="名字" maxLength={32} value={editing.name} onChange={(name) => setEditing({ id, name })} />
        <div className="m-voice-actions">
          <Button size="sm" variant="pri" disabled={busy} onClick={saveName}>保存名字</Button>
          <Button size="sm" variant="sec" onClick={() => setEditing({ id: "", name: "" })}>取消</Button>
        </div>
      </CardBlock>}
      {bench && <Row id={`voice-device-bench-badge-${id}`} title={bench.text} data-confirmed={bench.confirmed}
        trailing={<Button disabled={busy} id={`voice-device-bench-stop-${id}`} onClick={() => state.closeBenchWindow(device)}>立即结束测试</Button>} />}
    </Group>
    {device.status === "allowed" && <>
      <Group note={!session ? "这台小智离线了，连上后才能调节。" : null}>
        {controls.showVolume && <>
          <DeviceRange device={device} controls={controls} state={state} field="volume" label="设备音量" />
          <Row className="m-voice-action-row" leading={<VolumeX size={16} className="m-voice-action-ic" aria-hidden="true" />}
            title="静音" disabled={offline || !controls.canVolume} onClick={() => sendDeviceControl(device, "set_volume", { volume: 0 }, "已静音，重启小智后仍会保持静音")} />
        </>}
        {controls.showBrightness && <DeviceRange device={device} controls={controls} state={state} field="brightness" label="屏幕亮度" />}
        {controls.showTheme && <Row title="屏幕颜色" trailing={<Segmented aria-label="屏幕颜色" value={controls.theme}
          options={[{ value: "light", label: "浅色" }, { value: "dark", label: "深色" }]} disabled={offline || !controls.canTheme}
          onChange={(theme) => sendDeviceControl(device, "set_theme", { theme }, "已切换屏幕颜色")} />} />}
        {controls.showPressToTalk && <Row title="长按说话" subtitle="机器响时抗噪，关掉后单击唤醒"
          trailing={<Switch label="长按说话" checked={controls.talkMode === "press_to_talk"} disabled={offline || !controls.canPressToTalk}
            onChange={(on) => sendDeviceControl(device, "set_talk_mode", { mode: on ? "press_to_talk" : "click_to_talk" }, on ? "已切换为长按说话" : "已切换为单击唤醒")} />} />}
        {controls.showPreview && <Row className="m-voice-action-row" leading={<Send size={16} className="m-voice-action-ic" aria-hidden="true" />}
          title="把雕刻预览推到小智" disabled={offline}
          onClick={() => sendDeviceControl(device, "push_preview", undefined, (res) => formatPreviewDeliveryNotice(res?.delivery, controls))} />}
      </Group>
      {state.controlNotice[id] && <p className="m-voice-notice" role="status">{state.controlNotice[id]}</p>}
      <Group>
        <Row title="唤醒词" chevron onClick={() => go("wake", id)} />
        <Row title="屏幕画风" chevron onClick={() => go("face", id)} />
        <Row title="更新固件" value={device.firmware_version || "未知"} chevron onClick={() => go("fw", id)} />
      </Group>
    </>}
    {state.debugInject.showDeviceInput(device, Boolean(session)) && <Group label="模拟联调" note="跳过麦克风与识别，拒绝物理动作。">
      <CardBlock className="m-voice-card-form">
        <Field label="测试文字" maxLength={500} disabled={busy} value={inject}
          onChange={(text) => state.setInjectDrafts({ [id]: text })}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing && e.keyCode !== 229) state.sendDebugInjectText(device); }} />
        <div><Button size="sm" variant="pri" disabled={busy || !inject.trim()} onClick={() => state.sendDebugInjectText(device)}>发送测试文字</Button></div>
        {state.injectNotice[id] && <p role="status">{state.injectNotice[id]}</p>}
      </CardBlock>
    </Group>}
    <Group>
      <Disclosure title="硬件与协议详情">
        {controls.screenResolution && <Row title={controls.screenResolution + (controls.screenMonochrome === true ? " OLED" : " 彩屏")} />}
        {info.rows.map(([key, value]) => <Row key={key} title={key} subtitle={value} />)}</Disclosure>
      <Row className="m-voice-action-row" leading={<RefreshCw size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="刷新信息" subtitle={state.infoNotice[id]} disabled={offline} onClick={() => refreshDeviceInfo(device)} />
      <Row className="m-voice-action-row" leading={<RotateCcw size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title="重启设备" disabled={offline} onClick={() => rebootDevice(device)} />
    </Group>
    <Group>
      {view.canAllow && <Row className="m-voice-action-row" leading={<Check size={16} className="m-voice-action-ic" aria-hidden="true" />}
        title={device.status === "revoked" ? "重新允许" : "允许接入"} subtitle={view.conflictHint} disabled={busy || Boolean(view.conflictHint)} onClick={() => state.allow(device)} />}
      {view.canRevoke && <Row title="撤销允许" danger disabled={busy} onClick={() => state.revoke(device)} />}
      {view.canRemove && <Row title="移除设备" danger disabled={busy} onClick={() => state.remove(device)} />}
    </Group>
  </>;
}

export function UsbPage() {
  const builtin = useVoiceBuiltin();
  if (!builtin.status || builtin.status.error) return <Warn>暂时读不到服务地址，请先检查内置服务。</Warn>;
  return <div className="m-voice-embedded">
    <XiaozhiUsbProvisionCard serviceStatus={builtin.status} onSetStatus={builtin.setStatus} />
  </div>;
}
