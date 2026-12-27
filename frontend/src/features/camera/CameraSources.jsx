import React from "react";
import { USB_RESOLUTION_PRESETS, USB_FPS_PRESETS } from "./cameraState.js";
import { Lock, ArrowUpRight, Radio } from "lucide-react";
import { requestVoiceGoto } from "../../shared/lib/voiceRoutePaths.js";
import { NetworkCameraSettings } from "./NetworkCameraSettings.jsx";

export function CameraSources({
  showSourceTabs,
  availableSources,
  SOURCE_TAB_META,
  effectiveSource,
  handleSelectSource,
  handleSourceTabKeyDown,
  isUsbSource,
  usbStatusPill,
  usb,
  selectedUsbDeviceMissing,
  selectedUsbDevicePending,
  isMjpegSource,
  mjpegCaps,
  mjpegStatusPill,
  networkForm,
  mjpeg,
  voiceAccess,
  onNavigate,
  xiaozhi,
  setActionError,
  TONE_CLASS,
}) {
  return (
    <>
      {showSourceTabs && (
        <div
          className="camera-source-tabs"
          id="camera-source-tabs"
          data-count={availableSources.length}
          role="tablist"
          aria-label="视频源"
        >
          {availableSources.map((srcKey) => {
            const meta = SOURCE_TAB_META[srcKey];
            const Icon = meta.Icon;
            const activeTab = effectiveSource === srcKey;
            return (
              <button
                key={srcKey}
                type="button"
                role="tab"
                id={meta.id}
                aria-selected={activeTab}
                aria-controls={meta.panelId}
                tabIndex={activeTab ? 0 : -1}
                className={`camera-source-tab${activeTab ? " is-active" : ""}`}
                onClick={() => handleSelectSource(srcKey)}
                onKeyDown={(e) => handleSourceTabKeyDown(e, srcKey)}
              >
                <Icon size={13} aria-hidden="true" />
                <span>{meta.label}</span>
              </button>
            );
          })}
        </div>
      )}

      {isUsbSource ? (
        <div
          className="camera-usb-panel"
          id={showSourceTabs ? "camera-source-panel-usb" : "camera-usb-panel"}
          role={showSourceTabs ? "tabpanel" : undefined}
          aria-labelledby={showSourceTabs ? "camera-source-usb" : undefined}
        >
          <div className="camera-usb-inner" id={showSourceTabs ? "camera-usb-panel" : undefined}>
            <div className="camera-section-head">
              <h2>本机摄像头</h2>
              <span className={`ob-pill ${usbStatusPill.tone}`} id="camera-usb-status-pill">
                {usbStatusPill.label}
              </span>
            </div>
            <label className="camera-usb-field">
              <span>用哪个摄像头</span>
              <select
                id="camera-usb-device-select"
                className="text-input camera-usb-select"
                value={usb.selectedDeviceId}
                disabled={!usb.support.supported || usb.isStarting}
                onChange={(e) => usb.selectDevice(e.target.value)}
              >
                {selectedUsbDeviceMissing && (
                  <option value={usb.selectedDeviceId} disabled>
                    已断开的摄像头（请另选）
                  </option>
                )}
                {selectedUsbDevicePending && (
                  <option value={usb.selectedDeviceId}>
                    上次使用的摄像头
                  </option>
                )}
                {usb.devices.length === 0 ? (
                  <option value="">{selectedUsbDeviceMissing ? "重新选择默认摄像头" : "默认摄像头"}</option>
                ) : (
                  usb.devices.map((dev) => (
                    <option key={dev.deviceId} value={dev.deviceId}>
                      {dev.label}
                    </option>
                  ))
                )}
              </select>
            </label>
            <div className="camera-usb-preset-row">
              <label className="camera-usb-field">
                <span>清晰度</span>
                <select
                  id="camera-usb-resolution-select"
                  className="text-input camera-usb-select"
                  value={usb.resolutionPreset}
                  disabled={!usb.support.supported || usb.isStarting}
                  onChange={(e) => usb.selectResolutionPreset(e.target.value)}
                >
                  {USB_RESOLUTION_PRESETS.map((preset) => (
                    <option key={preset.id} value={preset.id}>
                      {preset.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="camera-usb-field">
                <span>帧率</span>
                <select
                  id="camera-usb-fps-select"
                  className="text-input camera-usb-select"
                  value={String(usb.fpsPreset)}
                  disabled={!usb.support.supported || usb.isStarting}
                  onChange={(e) => usb.selectFpsPreset(Number(e.target.value))}
                >
                  {USB_FPS_PRESETS.map((fpsVal) => (
                    <option key={fpsVal} value={String(fpsVal)}>
                      {fpsVal} FPS
                    </option>
                  ))}
                </select>
              </label>
            </div>
            {usb.isLive && (usb.hardwareControls.canLockFocus || usb.hardwareControls.canLockExposure) && (
              <div className="camera-usb-hw-row" id="camera-usb-hw-controls">
                {usb.hardwareControls.canLockFocus && (
                  <button
                    type="button"
                    id="camera-usb-focus-lock"
                    className={`camera-icon-btn camera-tool-chip${usb.hardwareControls.focusLocked ? " is-on" : ""}`}
                    aria-pressed={usb.hardwareControls.focusLocked}
                    onClick={() => void usb.toggleFocusLock()}
                  >
                    <Lock size={13} aria-hidden="true" />
                    <span>{usb.hardwareControls.focusLocked ? "已锁对焦" : "锁定对焦"}</span>
                  </button>
                )}
                {usb.hardwareControls.canLockExposure && (
                  <button
                    type="button"
                    id="camera-usb-exposure-lock"
                    className={`camera-icon-btn camera-tool-chip${usb.hardwareControls.exposureLocked ? " is-on" : ""}`}
                    aria-pressed={usb.hardwareControls.exposureLocked}
                    onClick={() => void usb.toggleExposureLock()}
                  >
                    <Lock size={13} aria-hidden="true" />
                    <span>{usb.hardwareControls.exposureLocked ? "已锁曝光" : "锁定曝光"}</span>
                  </button>
                )}
              </div>
            )}
            <p className="camera-usb-note">
              {usb.support.supported
                ? "记住上次选择，清晰度以镜头支持为准。切页或收进托盘就停。"
                : usb.support.reason}
            </p>
          </div>
        </div>
      ) : isMjpegSource ? (
    <NetworkCameraSettings
      showSourceTabs={showSourceTabs}
      mjpegCaps={mjpegCaps}
      mjpegStatusPill={mjpegStatusPill}
      {...networkForm}
      mjpeg={mjpeg}
      voiceAccess={voiceAccess}
      onNavigate={onNavigate}
    />
      ) : (
        <div
          id="camera-source-panel-xiaozhi"
          role={showSourceTabs ? "tabpanel" : undefined}
          aria-labelledby={showSourceTabs ? "camera-source-xiaozhi" : undefined}
        >
          <div className="camera-section-head">
            <h2>小智设备</h2>
            <span className="ob-pill ob-pill--off">{xiaozhi.view.devices.length} 台已允许</span>
          </div>
          {xiaozhi.view.devices.length === 0 ? (
            <div className="camera-empty-devices" id="camera-no-devices">
              <p>还没有已允许的小智设备。</p>
              <small>插上 USB 线在「语音中心 → 设备」一键配网并指向本机，开机后点一次允许即可。</small>
              {onNavigate && (
                <button
                  type="button"
                  className="btn btn-ghost camera-empty-action"
                  onClick={() => {
                    requestVoiceGoto({ tab: "devices", group: "device-usb-provision" });
                  }}
                >
                  <span>去 USB 一键配网</span>
                  <ArrowUpRight size={13} aria-hidden="true" />
                </button>
              )}
            </div>
          ) : (
            <div className="camera-device-list" role="listbox" aria-label="已允许的小智设备">
              {xiaozhi.view.devices.map((dev) => {
                const selected = dev.deviceId === xiaozhi.selectedDeviceId;
                const liveOnline = selected ? xiaozhi.captureState.online : dev.online;
                const liveCanCapture = selected ? xiaozhi.captureState.canCapture : dev.canCapture;
                const liveStateLabel = selected ? xiaozhi.captureState.sessionStateLabel : (dev.online ? dev.sessionStateLabel : "离线");
                const liveHasCamera = selected ? xiaozhi.captureState.hasCameraTool : dev.hasCameraTool;
                return (
                  <button
                    key={dev.deviceId}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    className={`camera-device-item${selected ? " is-selected" : ""}`}
                    onClick={() => {
                      setActionError("");
                      xiaozhi.selectDevice(dev.deviceId);
                    }}
                  >
                    <div className="camera-device-row">
                      <strong>{dev.title}</strong>
                      <span
                        className={`ob-pill ${
                          liveCanCapture ? TONE_CLASS.ok : liveOnline ? TONE_CLASS.warn : TONE_CLASS.off
                        }`}
                      >
                        {liveOnline ? liveStateLabel : "离线"}
                      </span>
                    </div>
                    <div className="camera-device-meta">
                      {dev.ip && <span>{dev.ip}</span>}
                      {dev.model && <span>{dev.model}</span>}
                      {liveHasCamera === true && <span>支持拍照</span>}
                      {liveHasCamera === false && <span>不支持拍照</span>}
                      {liveOnline && liveHasCamera === null && <span>正在读取能力…</span>}
                    </div>
                  </button>
                );
              })}
            </div>
          )}

          <div className="camera-service-row">
            <span
              className={`ob-pill ${!xiaozhi.isOfficialMode && xiaozhi.view.running ? TONE_CLASS.ok : TONE_CLASS.off}`}
              id="camera-service-pill"
              title={!xiaozhi.isOfficialMode && xiaozhi.view.running ? `内置语音端口 ${xiaozhi.view.httpPort}` : undefined}
            >
              <Radio size={12} aria-hidden="true" />
              <span>
                {xiaozhi.isOfficialMode
                  ? "当前运行方式是官方小智"
                  : xiaozhi.view.running
                    ? "内置语音运行中"
                    : "内置语音未启动"}
              </span>
            </span>
            {onNavigate && (
              <button
                type="button"
                className="btn btn-ghost camera-jump-voice"
                id="camera-open-voice-center"
                onClick={() => onNavigate("/device/voice")}
              >
                <span>语音中心</span>
                <ArrowUpRight size={13} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      )}
    </>
  );
}
