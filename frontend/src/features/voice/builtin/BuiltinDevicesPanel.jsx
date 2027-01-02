import React from "react";
import { ShieldCheck, ShieldOff, Trash2, Pencil, Check, X } from "lucide-react";
import { Button, Check as CheckBox, Field, IconButton, Pill, Range, Segmented, Warn } from "../../../ui/index.js";
import { VoiceGroup, gotoVoiceGroup } from "../../../ui/VoiceLayout.jsx";
import {
  builtinDeviceControlsView,
  deviceBenchBadge,
  builtinDeviceInfoView,
  builtinDeviceLivePhaseView,
  builtinDeviceView,
  formatPreviewDeliveryNotice,
} from "../../../shared/voice/voiceState.js";
import { formatTime } from "./shared.js";
import { DevicePushPanel } from "./DevicePushPanel.jsx";
import { useVoiceDevice } from "./useVoiceDevice.js";
import "./builtin.css";

export { useVoiceDevice };

const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

/** 已连接设备列表：允许 / 撤销 / 移除 / 改名 / 推送 / 在线快捷控制与硬件信息。 */
export function BuiltinDevicesPanel({ builtin }) {
  const {
    status, busy, editing, setEditing, expanded, setExpanded, pushOpen, setPushOpen, askingMap,
    controlDrafts, setControlDrafts, appliedControls, controlNotice, injectDrafts,
    setInjectDrafts, injectNotice, infoNotice, activeDevices, revokedDevices, sessions, autoAllow,
    debugInject, pending, everConnected, summary, toggleAutoAllow, allow, revoke, remove,
    saveName, refreshDeviceInfo, rebootDevice, sendDeviceControl, sendDebugInjectText,
    closeBenchWindow,
  } = useVoiceDevice({ builtin });
  if (!status) return <p className="m-vb-muted">正在读取内置服务状态…</p>;
  if (status.error) return <Warn tone="error">{status.error}</Warn>;

  const renderDeviceCard = (device, allowLabel = "允许") => {
    const view = builtinDeviceView(device);
    const session = sessions.find((item) => item.device_id === device.device_id) || null;
    const online = Boolean(session);
    const livePhase = builtinDeviceLivePhaseView(session);
    const benchBadge = deviceBenchBadge(session, status.poll_error);
    const details = builtinDeviceInfoView(device);
    const controls = builtinDeviceControlsView(device, session, status.device_prefs);
    const hasAnyControl =
      controls.showVolume ||
      controls.showBrightness ||
      controls.showTheme ||
      controls.showPreview ||
      controls.showPressToTalk;
    const draftCtrl = controlDrafts[device.device_id] || {};
    const appliedCtrl = online ? appliedControls[device.device_id] || {} : {};
    const curStatusJson = device.status_json || "";
    const appliedVol =
      appliedCtrl.volume && !(controls.liveVolumeKnown && curStatusJson !== appliedCtrl.volume.statusJson)
        ? appliedCtrl.volume.value
        : null;
    const appliedBri =
      appliedCtrl.brightness && !(controls.liveBrightnessKnown && curStatusJson !== appliedCtrl.brightness.statusJson)
        ? appliedCtrl.brightness.value
        : null;
    const knownVol = appliedVol ?? (controls.volumeKnown ? controls.volume : null);
    const knownBri = appliedBri ?? (controls.brightnessKnown ? controls.brightness : null);
    const volVal = draftCtrl.volume ?? appliedVol ?? controls.volume;
    const briVal = draftCtrl.brightness ?? appliedBri ?? controls.brightness;
    const deviceBusy = Boolean(askingMap[device.device_id]);

    return (
      <article className="m-vb-device-card" key={device.device_id} data-device-id={device.device_id}>
        <div className="m-vb-device-head">
          <div className="m-vb-device-info">
            {editing.id === device.device_id ? (
              <div className="m-vb-row">
                <Field
                  value={editing.name}
                  maxLength={32}
                  aria-label="设备名称"
                  onChange={(val) => setEditing({ id: device.device_id, name: val })}
                  onKeyDown={(e) => {
                    if (e.isComposing || e.keyCode === 229) return;
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void saveName();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      setEditing({ id: "", name: "" });
                    }
                  }}
                />
                <IconButton size="sm" shape="square" label="保存设备名称" onClick={saveName}>
                  <Check size={15} aria-hidden="true" />
                </IconButton>
                <IconButton size="sm" shape="square" label="取消" onClick={() => setEditing({ id: "", name: "" })}>
                  <X size={15} aria-hidden="true" />
                </IconButton>
              </div>
            ) : (
              <div className="m-vb-row">
                <b>{view.title}</b>
                <IconButton
                  size="sm"
                  shape="square"
                  disabled={Boolean(busy)}
                  label="修改名称"
                  title="修改设备备注名"
                  onClick={() => setEditing({ id: device.device_id, name: device.name || "" })}
                >
                  <Pencil size={14} aria-hidden="true" />
                </IconButton>
                <Pill tone={pillTone(view.tone)} className="m-vb-pill-sm">{view.text}</Pill>
                {benchBadge && (
                  <Pill
                    tone="warn"
                    className="m-vb-pill-sm"
                    id={`voice-device-bench-badge-${device.device_id}`}
                    data-confirmed={benchBadge.confirmed ? "true" : "false"}
                  >
                    {benchBadge.text}
                  </Pill>
                )}
              </div>
            )}
            <div className="m-vb-muted">
              {[
                device.name ? device.device_id : "",
                device.model || "",
                device.firmware_version ? `固件 ${device.firmware_version}` : "",
                `最近来访 ${formatTime(device.last_seen)}`,
              ].filter(Boolean).join(" · ")}
            </div>
            {livePhase && (
              <div className="m-vb-ok" data-device-live-phase={session?.state || "idle"}>
                {livePhase.text}
              </div>
            )}
          </div>

          {view.conflictHint && <p role="alert">{view.conflictHint}</p>}
          <div className="m-vb-row">
            {benchBadge && (
              <Button
                variant="pri"
                size="sm"
                id={`voice-device-bench-stop-${device.device_id}`}
                disabled={deviceBusy || Boolean(busy)}
                onClick={() => void closeBenchWindow(device)}
              >
                立即结束测试
              </Button>
            )}
            {view.canAllow && (
              <Button variant="pri" size="sm" disabled={Boolean(busy) || Boolean(view.conflictHint)} icon={<ShieldCheck size={14} />} onClick={() => allow(device)}>
                {allowLabel}
              </Button>
            )}
            {view.canRevoke && (
              <Button variant="sec" size="sm" disabled={Boolean(busy)} icon={<ShieldOff size={14} />} onClick={() => revoke(device)}>
                撤销
              </Button>
            )}
            {view.canRemove && (
              <Button
                variant="sec"
                size="sm"
                data-device-remove={device.device_id}
                disabled={Boolean(busy)}
                icon={<Trash2 size={14} />}
                onClick={() => remove(device)}
              >
                移除
              </Button>
            )}
            <Button
              variant="sec"
              size="sm"
              disabled={Boolean(busy)}
              onClick={() => setExpanded(expanded === device.device_id ? "" : device.device_id)}
              title="展开这台设备的在线快捷控制与设备信息"
            >
              {expanded === device.device_id ? "收起" : "控制与信息"}
            </Button>
            {device.status === "allowed" && (
              <Button
                variant="sec"
                size="sm"
                id={`voice-device-push-toggle-${device.device_id}`}
                aria-expanded={pushOpen === device.device_id}
                disabled={Boolean(busy)}
                onClick={() => setPushOpen(pushOpen === device.device_id ? "" : device.device_id)}
                title="给这台设备推送唤醒词、全屏画风或固件（每次推送都会单独确认）"
              >
                {pushOpen === device.device_id ? "收起推送" : "推送…"}
              </Button>
            )}
          </div>
        </div>

        {expanded === device.device_id && device.status === "allowed" && hasAnyControl && (
          <div className="m-vb-stack" id={`voice-device-controls-${device.device_id}`}>
            <div className="m-vb-between">
              <div className="m-vb-row">
                <b>小智硬件在线快捷控制</b>
                {controls.screenResolution && (
                  <Pill className="m-vb-pill-sm m-mono">
                    {controls.screenResolution}
                    {controls.screenMonochrome === true ? " OLED" : " 彩屏"}
                  </Pill>
                )}
              </div>
              <span className="m-vb-muted">
                {online ? "调节后自动记忆偏好，重连自动恢复" : "设备离线，上线后可即时调节"}
              </span>
            </div>
            <div className="m-vb-device-controls">
              {controls.showVolume && (
                <div className="m-vb-control-box">
                  <Range
                    label="扬声器音量"
                    valueText={`${volVal}%`}
                    min={0}
                    max={100}
                    step={5}
                    value={volVal}
                    aria-label="设备音量"
                    disabled={deviceBusy || !online || !controls.canVolume}
                    onChange={(val) =>
                      setControlDrafts((prev) => ({
                        ...prev,
                        [device.device_id]: { ...(prev[device.device_id] || {}), volume: val },
                      }))
                    }
                    onPointerUp={(e) => {
                      const nextVol = Number(e.currentTarget.value);
                      if (!deviceBusy && online && controls.canVolume && (knownVol === null || nextVol !== knownVol)) {
                        void sendDeviceControl(device, "set_volume", { volume: nextVol }, `音量已设为 ${nextVol}%`);
                      }
                    }}
                  />
                  <div className="m-vb-row">
                    {(knownVol === null || volVal !== knownVol) && (
                      <Button
                        size="sm"
                        variant="sec"
                        disabled={deviceBusy || !online || !controls.canVolume}
                        onClick={() => sendDeviceControl(device, "set_volume", { volume: volVal }, `音量已设为 ${volVal}%`)}
                      >
                        发送到小智
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="sec"
                      disabled={deviceBusy || !online || !controls.canVolume}
                      onClick={() => {
                        setControlDrafts((prev) => ({
                          ...prev,
                          [device.device_id]: { ...(prev[device.device_id] || {}), volume: 0 },
                        }));
                        sendDeviceControl(device, "set_volume", { volume: 0 }, "已静音（0%，设备重启后 MOSS 会自动恢复静音）");
                      }}
                    >
                      静音
                    </Button>
                  </div>
                </div>
              )}

              {controls.showBrightness && (
                <div className="m-vb-control-box">
                  <Range
                    label="屏幕亮度"
                    valueText={`${briVal}%`}
                    min={0}
                    max={100}
                    step={5}
                    value={briVal}
                    aria-label="设备屏幕亮度"
                    disabled={deviceBusy || !online || !controls.canBrightness}
                    onChange={(val) =>
                      setControlDrafts((prev) => ({
                        ...prev,
                        [device.device_id]: { ...(prev[device.device_id] || {}), brightness: val },
                      }))
                    }
                    onPointerUp={(e) => {
                      const nextBri = Number(e.currentTarget.value);
                      if (!deviceBusy && online && controls.canBrightness && (knownBri === null || nextBri !== knownBri)) {
                        void sendDeviceControl(device, "set_brightness", { brightness: nextBri }, `屏幕亮度已设为 ${nextBri}%`);
                      }
                    }}
                  />
                  {(knownBri === null || briVal !== knownBri) && (
                    <Button
                      size="sm"
                      variant="sec"
                      disabled={deviceBusy || !online || !controls.canBrightness}
                      onClick={() => sendDeviceControl(device, "set_brightness", { brightness: briVal }, `屏幕亮度已设为 ${briVal}%`)}
                    >
                      发送到小智
                    </Button>
                  )}
                </div>
              )}

              {(controls.showTheme || controls.showPreview) && (
                <div className="m-vb-control-box">
                  <span className="m-vb-field-label">
                    {controls.showTheme && controls.showPreview ? "屏幕主题与激光预览投屏" : controls.showTheme ? "屏幕主题" : "激光预览投屏"}
                  </span>
                  <div className="m-vb-row">
                    {controls.showTheme && (
                      <Segmented
                        size="sm"
                        label="屏幕主题"
                        value={controls.theme}
                        disabled={deviceBusy || !online || !controls.canTheme}
                        options={[
                          { value: "dark", label: "深色屏" },
                          { value: "light", label: "浅色屏" },
                        ]}
                        onChange={(theme) => sendDeviceControl(device, "set_theme", { theme }, theme === "dark" ? "已切换为深色主题" : "已切换为浅色主题")}
                      />
                    )}
                    {controls.showPreview && (
                      <Button
                        size="sm"
                        variant="pri"
                        disabled={deviceBusy || !online}
                        onClick={() =>
                          sendDeviceControl(
                            device,
                            "push_preview",
                            undefined,
                            (res) => formatPreviewDeliveryNotice(res?.delivery, controls),
                          )
                        }
                      >
                        {controls.screenMonochrome === true ? "投送预览参数卡" : "投送雕刻预览"}
                      </Button>
                    )}
                  </div>
                </div>
              )}

              {controls.showPressToTalk && (
                <div className="m-vb-control-box">
                  <span className="m-vb-field-label">按键拾音模式（排风抗噪）</span>
                  <Segmented
                    size="sm"
                    label="按键拾音模式"
                    value={controls.talkMode === "press_to_talk" ? "press_to_talk" : "click_to_talk"}
                    disabled={deviceBusy || !online || !controls.canPressToTalk}
                    options={[
                      { value: "click_to_talk", label: "单击唤醒" },
                      { value: "press_to_talk", label: "长按说话（抗噪）" },
                    ]}
                    onChange={(mode) =>
                      sendDeviceControl(
                        device,
                        "set_talk_mode",
                        { mode },
                        mode === "press_to_talk"
                          ? "已切换为「长按说话（抗噪）」模式：按住设备按键说话，松手即停"
                          : "已切换为「单击唤醒」模式（已同步写入设备闪存与上位机记忆）",
                      )
                    }
                  />
                </div>
              )}
            </div>
            {controlNotice[device.device_id] && <div className="m-vb-ok" role="status">{controlNotice[device.device_id]}</div>}
          </div>
        )}

        {pushOpen === device.device_id && device.status === "allowed" && <DevicePushPanel device={device} />}

        {expanded === device.device_id && debugInject.showDeviceInput(device, online) && (
          <div className="m-vb-control-box" id={`voice-device-inject-${device.device_id}`}>
            <b>发送测试文字（模拟联调）</b>
            <span className="m-vb-muted">跳过麦克风与识别，走完整后半段链路；自动带模拟标记并拒绝物理动作</span>
            <div className="m-vb-row">
              <Field
                id={`voice-device-inject-input-${device.device_id}`}
                maxLength={500}
                placeholder="输入要注入小智的话（例如：激光机现在什么状态）"
                value={injectDrafts[device.device_id] || ""}
                disabled={deviceBusy}
                onChange={(val) => setInjectDrafts((prev) => ({ ...prev, [device.device_id]: val }))}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && String(injectDrafts[device.device_id] || "").trim()) {
                    void sendDebugInjectText(device);
                  }
                }}
              />
              <Button
                variant="pri"
                size="sm"
                id={`voice-device-inject-send-${device.device_id}`}
                disabled={deviceBusy || !String(injectDrafts[device.device_id] || "").trim()}
                onClick={() => void sendDebugInjectText(device)}
              >
                发送测试文字
              </Button>
            </div>
            {injectNotice[device.device_id] && <div className="m-vb-ok" role="status">{injectNotice[device.device_id]}</div>}
          </div>
        )}

        {expanded === device.device_id && (
          <div className="m-vb-stack">
            <div className="m-vb-row">
              <Button size="sm" variant="sec" disabled={deviceBusy || !online} onClick={() => refreshDeviceInfo(device)}>
                刷新信息
              </Button>
              <Button size="sm" variant="sec" disabled={deviceBusy || !online} onClick={() => rebootDevice(device)}>
                重启设备
              </Button>
              {infoNotice[device.device_id] && <span className="m-vb-ok">{infoNotice[device.device_id]}</span>}
            </div>
            <details className="m-vb-fold" id={`voice-device-tech-${device.device_id}`}>
              <summary>硬件与协议详情（芯片、内存、音频握手、MAC）</summary>
              <div className="m-vb-fold-body">
                <p className="m-vb-muted">
                  版本与芯片来自开机上报，音频参数来自握手，「刷新信息」仅更新实时状态；设备端自带的回声消除不会在这里显示。
                </p>
                <div className="m-vb-table-wrap">
                  <table className="m-vb-table">
                    <tbody>
                      {details.rows.map(([label, value]) => (
                        <tr key={label}>
                          <th scope="row">{label}</th>
                          <td className="m-mono">{value}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            </details>
          </div>
        )}
      </article>
    );
  };

  return (
    <VoiceGroup id="builtin-devices" title="已连接设备" summary={summary} tone={pending ? "warn" : undefined} defaultOpen>
      <div className="m-vb-between">
        <p className="m-vb-muted">
          {autoAllow
            ? "已开启自动允许：之后新连入局域网的小智自动设为“已允许”并永久记住；已在排队的仍需逐台允许，已撤销设备仍拒绝连接。"
            : "新设备首次连入时会在屏幕中央弹窗确认，允许一次即永久记住，无需重启小智即可直接唤醒对话。"}
        </p>
        <CheckBox
          id="voice-device-auto-allow-switch"
          checked={autoAllow}
          disabled={Boolean(busy)}
          onChange={(checked) => void toggleAutoAllow(checked)}
          label="自动允许局域网新设备连接"
        />
      </div>
      <div className="m-vb-device-list" id="voice-builtin-devices">
        {activeDevices.length === 0 ? (
          <div className="m-vb-row">
            <span className="m-vb-muted">
              {revokedDevices.length > 0
                ? "当前没有已允许或待允许的设备；已撤销设备收在下方分组。"
                : "还没有设备连接过。启动服务并把设备 OTA 地址指向本机后，设备会出现在这里。"}
            </span>
            {!everConnected && (
              <Button
                variant="pri"
                size="sm"
                id="voice-devices-empty-usb-provision"
                onClick={() => gotoVoiceGroup("devices", "device-usb-provision", "xiaozhi-usb-port-select")}
              >
                用 USB 一键配网
              </Button>
            )}
          </div>
        ) : (
          activeDevices.map((device) => renderDeviceCard(device, "允许"))
        )}
        {revokedDevices.length > 0 && (
          <details className="m-vb-fold" id="voice-revoked-devices">
            <summary>已撤销（{revokedDevices.length} 台）</summary>
            <div className="m-vb-fold-body">
              {revokedDevices.map((device) => renderDeviceCard(device, "重新允许"))}
            </div>
          </details>
        )}
      </div>
    </VoiceGroup>
  );
}
