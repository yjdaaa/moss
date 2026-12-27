import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { drawTargetLabel, drawTargetReady } from "../../shared/engrave/drawConnection.js";
import { writeMachineMotion } from "../../shared/materials/fillOptions.js";
import {
  connectionTargetKey, emitDeviceLog, probeControllerConnection,
  syncHardwareMachineFeatures, syncHardwareWorkspaceLimits,
} from "../../shared/device/deviceConnection.js";
import { applyAuthoritativeMachineProfilesSnapshot, clearTargetMachineProfile } from "../../shared/device/machineProfileSync.js";

// 保留旧页的快捷连接和用户确认后复核。仅由点击或原发送执行器调用，切页和编辑地址不探测。
export function useLaserProbe(connectionForm, setConnectionStatus) {
  const formRef = useRef(connectionForm);
  formRef.current = connectionForm;
  const epoch = useRef(0);
  const target = connectionTargetKey(connectionForm);
  useEffect(() => { epoch.current += 1; }, [target]);
  const [connecting, setConnecting] = useState(false);

  const probe = useCallback(async (statusRef, manual = false) => {
    const form = formRef.current;
    const request = ++epoch.current;
    const outcome = await probeControllerConnection(postJson, form);
    if (request !== epoch.current || connectionTargetKey(form) !== connectionTargetKey(formRef.current)) return false;
    statusRef.current = outcome.status;
    setConnectionStatus(outcome.status);
    if (outcome.connected) {
      if (!outcome.deferredHandshake) {
        if (outcome.machineProfiles) applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
        const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, form, undefined, outcome.handshakeMeta);
        if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) void clearTargetMachineProfile(form);
        syncHardwareMachineFeatures(outcome.status?.features ?? null, form);
        writeMachineMotion(outcome.machineLimits, form);
      }
      emitDeviceLog("DEVICE", outcome.text, outcome.logLevel || "ok");
    } else if (manual) {
      emitDeviceLog("DEVICE", outcome.text, outcome.logLevel || "warn");
      void showAlert(outcome.text, { title: "连接设备未成功", tone: "warning" });
    }
    return outcome.connected;
  }, [setConnectionStatus]);

  const quickConnect = async (session) => {
    if (connecting || session.preview.busy || session.framing.framingBusy || session.activeJobs.length || !drawTargetReady(connectionForm)) return;
    setConnecting(true);
    emitDeviceLog("DEVICE", `正在连接 ${drawTargetLabel(connectionForm)}…`, "info");
    try {
      await probe(session.connectionStatusRef, true);
    } finally {
      setConnecting(false);
    }
  };
  return { probe, quickConnect, connecting };
}
