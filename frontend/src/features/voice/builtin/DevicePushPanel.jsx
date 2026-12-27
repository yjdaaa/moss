import React, { useCallback, useEffect, useRef, useState } from "react";
import { showAlert } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { screenPackDeviceView, voiceErrorText } from "../../../shared/voice/voiceState.js";
import { useVoiceSurfaceVisible } from "../../../components/VoiceLayout.jsx";
import {
  FIRMWARE_OFFERED_TEXT,
  WAKE_DRAFT_PENDING_HINT,
  offerFirmwareToDevice,
  pushWakeWordToDevice,
  quickPackTarget,
  useWakeDraftPending,
  useWakeWithScreen,
} from "./devicePush.js";

const DEVICE_PUSH_POLL_MS = 5000;

export function shouldPollDevicePush({ surfaceVisible, hidden, busy, inFlight }) {
  return Boolean(surfaceVisible && !hidden && !busy && !inFlight);
}

/**
 * “已连接设备”里一台设备的推送面板（n213 ④）：推送唤醒词、恢复“你好小智”、一键刷入全屏画风、推送固件。
 * 每个按钮都先弹这一台自己的确认框，确认后才向后端发送；展开时现读一次唤醒词与固件状态（只读）。
 */
export function DevicePushPanel({ device }) {
  const deviceId = device.device_id;
  const surfaceVisible = useVoiceSurfaceVisible();
  const [wake, setWake] = useState(null);
  const [firmware, setFirmware] = useState(null);
  const [loadError, setLoadError] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [withScreen] = useWakeWithScreen();
  const draftPending = useWakeDraftPending();
  const mountedRef = useRef(true);
  const busyRef = useRef(false);
  const inFlightRef = useRef(false);

  const load = useCallback(async () => {
    const [wakeResult, fwResult] = await Promise.allSettled([voiceApi.wakewordStatus(), voiceApi.firmwareStatus()]);
    if (!mountedRef.current) return;
    if (wakeResult.status === "fulfilled") setWake(wakeResult.value);
    if (fwResult.status === "fulfilled") setFirmware(fwResult.value);
    const failed = [wakeResult, fwResult].find((item) => item.status === "rejected");
    setLoadError(failed ? voiceErrorText(failed.reason) : "");
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // 面板可见期间每 5 秒重读一次：设备上线、读完能力（tools_loading 结束）后状态自己更新；切标签、收起分组或卸载即停。
  // 推送进行中（含确认框）不轮询，免得中途刷新界面。
  useEffect(() => {
    if (!surfaceVisible) return undefined;
    const runLoad = (checkHidden) => {
      if (!shouldPollDevicePush({ surfaceVisible: true, hidden: checkHidden && document.hidden, busy: busyRef.current, inFlight: inFlightRef.current })) {
        return;
      }
      inFlightRef.current = true;
      void load().finally(() => {
        inFlightRef.current = false;
      });
    };
    runLoad(false);
    const timer = setInterval(() => runLoad(true), DEVICE_PUSH_POLL_MS);
    return () => clearInterval(timer);
  }, [surfaceVisible, load]);

  const guard = async (work) => {
    busyRef.current = true;
    setBusy(true);
    setNotice("");
    try {
      const text = await work();
      if (text && mountedRef.current) setNotice(text);
      await load();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "推送失败", tone: "error" });
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const wakeDevice = Array.isArray(wake?.devices) ? wake.devices.find((item) => item.device_id === deviceId) : null;
  const word = wake?.word;
  const packView = wakeDevice ? screenPackDeviceView(wakeDevice) : null;
  const artifacts = Array.isArray(firmware?.artifacts) ? firmware.artifacts : [];
  const firmwareDevice = Array.isArray(firmware?.devices) ? firmware.devices.find((item) => item.device_id === deviceId) : null;

  const pushWake = (target, forceScreen = false) =>
    guard(async () => {
      const result = await pushWakeWordToDevice({ device: wakeDevice, target, withScreen, forceScreen, word, base: wake?.base });
      return result?.text || "";
    });
  const pushFirmware = (artifact) =>
    guard(async () => {
      const result = await offerFirmwareToDevice({
        device: { ...device, ...(firmwareDevice || {}) },
        artifact,
        offerHours: firmware?.offer_hours ?? 24,
      });
      return result ? FIRMWARE_OFFERED_TEXT : "";
    });

  let wakeNote = "";
  if (!wake) wakeNote = loadError ? "" : "正在读取…";
  else if (!wake.running) wakeNote = "内置语音服务未运行，唤醒词与全屏画风要等服务运行、设备在线才能推送。";
  else if (!wakeDevice) wakeNote = "这台设备现在不在线，上线后才能推送唤醒词与全屏画风。";
  else if (!wakeDevice.supported) {
    wakeNote = wakeDevice.tools_loading ? "正在读取设备能力…" : "固件不支持在线更新资源包（需要小智固件 2.0.2 以上、v2 分区表），不能推送唤醒词。";
  }

  return (
    <div className="voice-device-controls" id={`voice-device-push-panel-${deviceId}`}>
      <div className="voice-device-controls-head">
        <b>推送到这台设备</b>
        <span className="voice-muted">每个按钮都会先让你确认这一台，不会批量静默推送；设备会重启并自己下载。</span>
      </div>
      {loadError && <p className="voice-bad" role="alert">读取推送状态失败：{loadError}</p>}
      <div className="voice-stack">
        <div className="voice-device-control-item">
          <span className="voice-device-control-label">
            <span>唤醒词与全屏画风</span>
            {packView && wakeDevice?.supported && <small className="voice-muted">{packView.text}</small>}
          </span>
          {wakeNote ? (
            <span className="voice-muted">{wakeNote}</span>
          ) : wakeDevice?.supported ? (
            <span className="voice-actions">
              <button
                type="button"
                className="btn btn-ghost"
                id={`voice-device-push-wake-${deviceId}`}
                disabled={busy || !word || draftPending}
                title={draftPending ? WAKE_DRAFT_PENDING_HINT : undefined}
                onClick={() => void pushWake("custom")}
              >
                推送“{word?.text}”
              </button>
              <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void pushWake("default")}>
                恢复“你好小智”
              </button>
              {packView?.canQuickPack && (
                <button
                  type="button"
                  className="btn btn-ghost"
                  data-device-quick-pack={deviceId}
                  disabled={busy}
                  onClick={() => void pushWake(quickPackTarget(wakeDevice, word), true)}
                >
                  {packView.quickLabel}
                </button>
              )}
              {draftPending && (
                <small className="voice-muted" id={`voice-device-push-draft-hint-${deviceId}`}>{WAKE_DRAFT_PENDING_HINT}</small>
              )}
            </span>
          ) : null}
        </div>
        <div className="voice-device-control-item">
          <span className="voice-device-control-label">
            <span>固件</span>
            {firmwareDevice && <small className="voice-muted">当前 {firmwareDevice.firmware_version || "未知"}</small>}
          </span>
          {!firmware ? (
            <span className="voice-muted">{loadError ? "" : "正在读取…"}</span>
          ) : artifacts.length === 0 ? (
            <span className="voice-muted">还没有导入固件：先在下面「固件升级」里导入自己编译的应用固件。</span>
          ) : (
            <span className="voice-actions">
              {artifacts.map((artifact) => (
                <button
                  key={artifact.sha256}
                  type="button"
                  className="btn btn-ghost"
                  data-device-push-firmware={artifact.sha256}
                  disabled={busy}
                  onClick={() => void pushFirmware(artifact)}
                >
                  推送固件 {artifact.version}
                  {artifact.project ? ` · ${artifact.project}` : ""}
                </button>
              ))}
            </span>
          )}
        </div>
      </div>
      {notice && <div className="voice-ok" role="status" id={`voice-device-push-notice-${deviceId}`}>{notice}</div>}
    </div>
  );
}
