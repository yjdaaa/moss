import { useState } from "react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  AUTO_ALLOW_DEVICES_CONFIRM_OPTIONS,
  AUTO_ALLOW_DEVICES_CONFIRM_TEXT,
  allowDeviceConfirmText,
  builtinDeviceView,
  debugInjectStateView,
  hasBuiltinDeviceHistory,
  partitionBuiltinDevices,
  removeDeviceConfirmText,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";

/** 设备：允许 / 撤销 / 移除 / 改名 / 推送 / 在线快捷控制与设备信息状态钩子。 */
export function useVoiceDevice({ builtin }) {
  const { status, busy, act } = builtin;
  const [editing, setEditing] = useState({ id: "", name: "" });
  const [expanded, setExpanded] = useState("");
  const [pushOpen, setPushOpen] = useState("");
  const [askingMap, setAskingMap] = useState({});
  const setDeviceAsking = (deviceId, on) => {
    setAskingMap((prev) => {
      if (on) return { ...prev, [deviceId]: true };
      if (!prev[deviceId]) return prev;
      const next = { ...prev };
      delete next[deviceId];
      return next;
    });
  };
  const [controlDrafts, setControlDrafts] = useState({});
  const [appliedControls, setAppliedControls] = useState({});
  const [controlNotice, setControlNotice] = useState({});
  const [injectDrafts, setInjectDrafts] = useState({});
  const [injectNotice, setInjectNotice] = useState({});
  const [infoNotice, setInfoNotice] = useState({});
  if (!status || status.error) return { status };

  const devices = Array.isArray(status.devices) ? status.devices : [];
  const { activeDevices, revokedDevices } = partitionBuiltinDevices(devices);
  const sessions = Array.isArray(status.sessions) ? status.sessions : [];
  const autoAllow = status.local?.settings?.auto_allow_devices === true;
  const debugInject = debugInjectStateView(status);
  const pending = activeDevices.filter((device) => builtinDeviceView(device).status === "pending").length;
  const everConnected = hasBuiltinDeviceHistory(status);
  const summary = everConnected
    ? [
        `${activeDevices.length} 台`,
        `${sessions.length} 台在线`,
        pending ? `${pending} 台待允许` : "",
        revokedDevices.length ? `${revokedDevices.length} 台已撤销` : "",
      ]
        .filter(Boolean)
        .join(" · ")
    : "还没有设备连接过";

  const toggleAutoAllow = async (on) => {
    if (on) {
      const ok = await showConfirm(
        AUTO_ALLOW_DEVICES_CONFIRM_TEXT,
        AUTO_ALLOW_DEVICES_CONFIRM_OPTIONS,
      );
      if (!ok) return;
    }
    await act(on ? "开启自动允许新设备" : "关闭自动允许新设备", () =>
      voiceApi.localSave({ auto_allow_devices: on }),
    );
  };

  const allow = async (device) => {
    if (!(await showConfirm(allowDeviceConfirmText(device), { title: "允许此设备？", tone: "warning", confirmText: "允许" }))) return;
    await act("允许设备", () => voiceApi.deviceSetStatus(device.device_id, "allowed"));
  };
  const revoke = async (device) => {
    const view = builtinDeviceView(device);
    const message = view.conflictHint
      ? `撤销后，设备“${view.title}”仍会被拦截。请在已撤销列表中移除记录，重连后手动允许。`
      : `撤销后，设备“${view.title}”将无法再连接内置语音服务，直到重新允许。`;
    if (!(await showConfirm(message, { title: "撤销此设备？", tone: "warning", danger: true, confirmText: "撤销" }))) return;
    await act("撤销设备", () => voiceApi.deviceSetStatus(device.device_id, "revoked"));
  };
  const remove = async (device) => {
    if (
      !(await showConfirm(removeDeviceConfirmText(device, autoAllow), {
        title: "移除此设备？",
        tone: "warning",
        danger: true,
        confirmText: "移除",
      }))
    ) {
      return;
    }
    const id = device.device_id;
    if (expanded === id) setExpanded("");
    if (pushOpen === id) setPushOpen("");
    if (editing.id === id) setEditing({ id: "", name: "" });
    const dropKey = (setter) => setter((prev) => {
      if (!(id in prev)) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
    dropKey(setControlDrafts);
    dropKey(setAppliedControls);
    dropKey(setControlNotice);
    await act("移除设备", () => voiceApi.deviceRemove(id));
  };
  const saveName = async () => {
    const { id, name } = editing;
    setEditing({ id: "", name: "" });
    await act("修改名称", () => voiceApi.deviceRename(id, name));
  };
  const refreshDeviceInfo = async (device) => {
    setDeviceAsking(device.device_id, true);
    setInfoNotice((prev) => ({ ...prev, [device.device_id]: "" }));
    try {
      await voiceApi.deviceRequest(device.device_id, "refresh_info");
      setInfoNotice((prev) => ({ ...prev, [device.device_id]: "已请求设备上报信息，回包后自动更新（一般 1~2 秒）" }));
    } catch (error) {
      void builtin.refresh?.();
      await showAlert(voiceErrorText(error), { title: "刷新信息失败", tone: "error" });
    } finally {
      setDeviceAsking(device.device_id, false);
    }
  };
  const rebootDevice = async (device) => {
    const view = builtinDeviceView(device);
    if (!(await showConfirm(
      `重启设备“${view.title}”？正在进行的对话会中断，屏幕会黑一下；重启后它会重新上报固件版本。`,
      { title: "重启设备？", tone: "warning", danger: true, confirmText: "重启" },
    ))) return;
    setDeviceAsking(device.device_id, true);
    try {
      await voiceApi.deviceRequest(device.device_id, "reboot");
      await showAlert("已发送重启指令，设备会在几秒后重新连接。", { title: "已发送", tone: "success" });
    } catch (error) {
      void builtin.refresh?.();
      await showAlert(voiceErrorText(error), { title: "重启设备失败", tone: "error" });
    } finally {
      setDeviceAsking(device.device_id, false);
    }
  };
  const sendDeviceControl = async (device, request, value, doneText) => {
    setDeviceAsking(device.device_id, true);
    setControlNotice((prev) => ({ ...prev, [device.device_id]: "" }));
    try {
      const res = await voiceApi.deviceRequest(device.device_id, request, value);
      if (request === "set_volume" && typeof value?.volume === "number") {
        const statusJson = device.status_json || "";
        setAppliedControls((prev) => ({
          ...prev,
          [device.device_id]: { ...(prev[device.device_id] || {}), volume: { value: value.volume, statusJson } },
        }));
        setControlDrafts((prev) => {
          const cur = prev[device.device_id];
          if (!cur || !("volume" in cur)) return prev;
          const rest = { ...cur };
          delete rest.volume;
          return { ...prev, [device.device_id]: rest };
        });
      } else if (request === "set_brightness" && typeof value?.brightness === "number") {
        const statusJson = device.status_json || "";
        setAppliedControls((prev) => ({
          ...prev,
          [device.device_id]: { ...(prev[device.device_id] || {}), brightness: { value: value.brightness, statusJson } },
        }));
        setControlDrafts((prev) => {
          const cur = prev[device.device_id];
          if (!cur || !("brightness" in cur)) return prev;
          const rest = { ...cur };
          delete rest.brightness;
          return { ...prev, [device.device_id]: rest };
        });
      }
      const noticeText = typeof doneText === "function" ? doneText(res) : doneText;
      setControlNotice((prev) => ({ ...prev, [device.device_id]: noticeText }));
      void builtin.refresh?.();
    } catch (error) {
      setControlDrafts((prev) => {
        if (!(device.device_id in prev)) return prev;
        const next = { ...prev };
        delete next[device.device_id];
        return next;
      });
      void builtin.refresh?.();
      await showAlert(voiceErrorText(error), { title: "设备操作失败", tone: "error" });
    } finally {
      setDeviceAsking(device.device_id, false);
    }
  };
  const sendDebugInjectText = async (device) => {
    const text = String(injectDrafts[device.device_id] || "").trim();
    if (!text) return;
    setDeviceAsking(device.device_id, true);
    setInjectNotice((prev) => ({ ...prev, [device.device_id]: "" }));
    try {
      const ack = await voiceApi.deviceRequest(device.device_id, "inject_text", { text });
      setInjectDrafts((prev) => ({ ...prev, [device.device_id]: "" }));
      const turnText = ack?.turn ? `（模拟第 ${ack.turn} 轮）` : "（模拟轮次）";
      setInjectNotice((prev) => ({ ...prev, [device.device_id]: `已注入测试文字${turnText}，已触发后半段对话链路` }));
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "发送测试文字失败", tone: "error" });
    } finally {
      setDeviceAsking(device.device_id, false);
    }
  };
  const closeBenchWindow = async (device) => {
    setDeviceAsking(device.device_id, true);
    try {
      await voiceApi.deviceRequest(device.device_id, "close_bench_window");
      builtin.benchWindowEnded(device.device_id);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "结束整体测试失败", tone: "error" });
    } finally {
      setDeviceAsking(device.device_id, false);
    }
  };

  return {
    status, busy, editing, setEditing, expanded, setExpanded, pushOpen, setPushOpen, askingMap,
    controlDrafts, setControlDrafts, appliedControls, controlNotice, injectDrafts,
    setInjectDrafts, injectNotice, infoNotice, activeDevices, revokedDevices, sessions, autoAllow,
    debugInject, pending, everConnected, summary, toggleAutoAllow, allow, revoke, remove,
    saveName, refreshDeviceInfo, rebootDevice, sendDeviceControl, sendDebugInjectText,
    closeBenchWindow,
  };
}
