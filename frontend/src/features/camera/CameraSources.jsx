import React from "react";
import { ArrowUpRight, Lock, Radio } from "lucide-react";
import { Button, CardBlock, Pill, Row } from "../../ui/index.js";
import { CAMERA_SOURCE_MJPEG, CAMERA_SOURCE_USB, USB_FPS_PRESETS, USB_RESOLUTION_PRESETS } from "./cameraState.js";
import { requestVoiceGoto } from "../../shared/lib/voiceRoutePaths.js";
import { NetworkCameraSettings } from "./NetworkCameraSettings.jsx";

export function CameraSources({
  embedded = false,
  part = "all",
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
  TONE_MAP,
}) {
  const sourceSubtitle = (srcKey) => {
    if (srcKey === CAMERA_SOURCE_USB) return usbStatusPill.label;
    if (srcKey === CAMERA_SOURCE_MJPEG) {
      return mjpeg.isStreaming || mjpeg.isConnecting || mjpeg.isReconnecting
        ? mjpegStatusPill.label
        : (mjpegCaps.canWatchShare ? "观看电脑分享画面" : "用闲置手机当摄像头");
    }
    return xiaozhi.view.devices.length > 0
      ? `${xiaozhi.view.devices.length} 台已允许`
      : "让小智看一眼材料";
  };

  if (part === "tabs") {
    if (!showSourceTabs) return null;
    return (
      <div
        className="m-split-cards m-camera-source-cards"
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
              className={`m-split-card-btn${activeTab ? " is-active" : ""}`}
              onClick={() => handleSelectSource(srcKey)}
              onKeyDown={(e) => handleSourceTabKeyDown(e, srcKey)}
            >
              <span className="m-split-card-ic" aria-hidden="true">
                <Icon />
              </span>
              <b className="m-split-card-title">{meta.label}</b>
              <span className="m-split-card-sub">{sourceSubtitle(srcKey)}</span>
            </button>
          );
        })}
      </div>
    );
  }

  const renderInlineTabs = part !== "panel" && !embedded && showSourceTabs;

  return (
    <>
      {renderInlineTabs ? (
        <div className="m-camera-tabs-wrap">
          <div
            className="m-camera-tabs"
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
                  className={`m-camera-tab${activeTab ? " is-active" : ""}`}
                  onClick={() => handleSelectSource(srcKey)}
                  onKeyDown={(e) => handleSourceTabKeyDown(e, srcKey)}
                >
                  <Icon aria-hidden="true" />
                  <span>{meta.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      {isUsbSource ? (
        <div
          className="m-camera-panel"
          id={showSourceTabs ? "camera-source-panel-usb" : "camera-usb-panel"}
          role={showSourceTabs ? "tabpanel" : undefined}
          aria-labelledby={showSourceTabs ? "camera-source-usb" : undefined}
        >
          <div id={showSourceTabs ? "camera-usb-panel" : undefined}>
            <Row
              title="本机摄像头"
              trailing={(
                <Pill tone={usbStatusPill.tone} id="camera-usb-status-pill">
                  {usbStatusPill.label}
                </Pill>
              )}
            />
            <Row
              title={<label htmlFor="camera-usb-device-select">用哪个摄像头</label>}
              trailing={(
                <select
                  id="camera-usb-device-select"
                  className="m-camera-select"
                  value={usb.selectedDeviceId}
                  disabled={!usb.support.supported || usb.isStarting}
                  onChange={(e) => usb.selectDevice(e.target.value)}
                >
                  {selectedUsbDeviceMissing ? (
                    <option value={usb.selectedDeviceId} disabled>
                      已断开的摄像头（请另选）
                    </option>
                  ) : null}
                  {selectedUsbDevicePending ? (
                    <option value={usb.selectedDeviceId}>上次使用的摄像头</option>
                  ) : null}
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
              )}
            />
            <Row
              title={<label htmlFor="camera-usb-resolution-select">清晰度</label>}
              trailing={(
                <select
                  id="camera-usb-resolution-select"
                  className="m-camera-select"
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
              )}
            />
            <Row
              title={<label htmlFor="camera-usb-fps-select">帧率</label>}
              trailing={(
                <select
                  id="camera-usb-fps-select"
                  className="m-camera-select"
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
              )}
            />
            {usb.isLive && (usb.hardwareControls.canLockFocus || usb.hardwareControls.canLockExposure) ? (
              <CardBlock className="m-camera-actions" id="camera-usb-hw-controls">
                {usb.hardwareControls.canLockFocus ? (
                  <Button
                    size="sm"
                    variant={usb.hardwareControls.focusLocked ? "pri" : "sec"}
                    id="camera-usb-focus-lock"
                    aria-pressed={usb.hardwareControls.focusLocked}
                    icon={<Lock aria-hidden="true" />}
                    onClick={() => void usb.toggleFocusLock()}
                  >
                    {usb.hardwareControls.focusLocked ? "已锁对焦" : "锁定对焦"}
                  </Button>
                ) : null}
                {usb.hardwareControls.canLockExposure ? (
                  <Button
                    size="sm"
                    variant={usb.hardwareControls.exposureLocked ? "pri" : "sec"}
                    id="camera-usb-exposure-lock"
                    aria-pressed={usb.hardwareControls.exposureLocked}
                    icon={<Lock aria-hidden="true" />}
                    onClick={() => void usb.toggleExposureLock()}
                  >
                    {usb.hardwareControls.exposureLocked ? "已锁曝光" : "锁定曝光"}
                  </Button>
                ) : null}
              </CardBlock>
            ) : null}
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
          className="m-camera-panel"
          id="camera-source-panel-xiaozhi"
          role={showSourceTabs ? "tabpanel" : undefined}
          aria-labelledby={showSourceTabs ? "camera-source-xiaozhi" : undefined}
        >
          <Row
            title="小智设备"
            trailing={<Pill tone="neutral">{xiaozhi.view.devices.length} 台已允许</Pill>}
          />
          {xiaozhi.view.devices.length === 0 ? (
            <CardBlock className="m-camera-stack" id="camera-no-devices">
              <p className="m-camera-note">
                还没有已允许的小智设备。插上 USB 线在「设备 → 小智」一键配网并指向本机，开机后点一次允许即可。
              </p>
              {onNavigate ? (
                <div className="m-camera-actions">
                  <Button
                    size="sm"
                    variant="sec"
                    icon={<ArrowUpRight aria-hidden="true" />}
                    onClick={() => requestVoiceGoto({ tab: "devices", group: "device-usb-provision" })}
                  >
                    去 USB 一键配网
                  </Button>
                </div>
              ) : null}
            </CardBlock>
          ) : (
            <div className="m-camera-device-list" role="listbox" aria-label="已允许的小智设备">
              {xiaozhi.view.devices.map((dev) => {
                const selected = dev.deviceId === xiaozhi.selectedDeviceId;
                const liveOnline = selected ? xiaozhi.captureState.online : dev.online;
                const liveStateLabel = selected ? xiaozhi.captureState.sessionStateLabel : (dev.online ? dev.sessionStateLabel : "离线");
                const liveHasCamera = selected ? xiaozhi.captureState.hasCameraTool : dev.hasCameraTool;
                const metaParts = [
                  dev.ip,
                  dev.model,
                  liveHasCamera === true ? "支持拍照" : liveHasCamera === false ? "不支持拍照" : (liveOnline ? "正在读取能力…" : ""),
                ].filter(Boolean);
                return (
                  <Row
                    key={dev.deviceId}
                    role="option"
                    aria-selected={selected}
                    title={dev.title}
                    subtitle={metaParts.join(" · ") || null}
                    value={liveOnline ? liveStateLabel : "离线"}
                    selected={selected}
                    onClick={() => {
                      setActionError("");
                      xiaozhi.selectDevice(dev.deviceId);
                    }}
                  />
                );
              })}
            </div>
          )}

          <Row
            title="语音服务"
            trailing={(
              <div className="m-camera-actions">
                <Pill
                  tone={!xiaozhi.isOfficialMode && xiaozhi.view.running ? TONE_MAP.ok : "neutral"}
                  id="camera-service-pill"
                  title={!xiaozhi.isOfficialMode && xiaozhi.view.running ? `内置语音端口 ${xiaozhi.view.httpPort}` : undefined}
                >
                  <Radio size={12} aria-hidden="true" />
                  <span>
                    {xiaozhi.isOfficialMode
                      ? "官方小智"
                      : xiaozhi.view.running
                        ? "内置语音运行中"
                        : "内置语音未启动"}
                  </span>
                </Pill>
                {onNavigate ? (
                  <Button
                    size="sm"
                    variant="sec"
                    id="camera-open-voice-center"
                    icon={<ArrowUpRight aria-hidden="true" />}
                    onClick={() => onNavigate("/device/voice")}
                  >
                    语音中心
                  </Button>
                ) : null}
              </div>
            )}
          />
        </div>
      )}
    </>
  );
}
