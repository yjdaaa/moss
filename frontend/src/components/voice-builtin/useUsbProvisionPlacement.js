import { useEffect, useRef } from "react";
import { shouldPromoteUsbProvision } from "../../voiceState.js";
import { setVoiceGroupOpen } from "../VoiceLayout.jsx";

export const USB_PROVISION_GROUP_ID = "device-usb-provision";

export function createUsbPlacementState() {
  return { promoted: false, wasActive: false, decided: false };
}

/**
 * 纯排位状态机：只在进入设备标签（或进入时状态刚读回）那一次判定排位，
 * 标签停留期间增删设备都不改排位，重进标签才按最新设备历史重新排位。
 */
export function nextUsbPlacementState(prev, { active, enabled, status }) {
  if (!enabled) {
    return { promoted: false, wasActive: Boolean(active), decided: false };
  }
  if (!active) {
    return { promoted: prev.promoted, wasActive: false, decided: false };
  }
  const entering = !prev.wasActive;
  const decided = entering ? false : prev.decided;
  if (decided) {
    return { promoted: prev.promoted, wasActive: true, decided: true };
  }
  const statusKnown = Boolean(status) && !status.error && Array.isArray(status.devices);
  if (!statusKnown) {
    return { promoted: entering ? false : prev.promoted, wasActive: true, decided: false };
  }
  return {
    promoted: shouldPromoteUsbProvision(status),
    wasActive: true,
    decided: true,
  };
}

/**
 * 设备标签里「USB 一键配网写地址」排在哪（2026-12-06 优化上下顺序）：
 * 还没有任何设备连过（含已撤销）时，新用户的第一步就是插线配网，置顶排在第一位并自动展开；
 * 有设备连过后排在「唤醒词」之后、「固件升级（进阶）」之前，默认收起（但不自动收起已展开项，避免 lazy 卸载冲掉草稿、日志与写入结果）。
 *
 * 排位只在进入设备标签时判定一次，停留期间设备连上或被删空都不中途挪动卡片。
 * 自动展开不写入折叠偏好。返回 true 表示当前应置顶排第一位。
 */
export function useUsbProvisionPlacement({ active, enabled, status }) {
  const stateRef = useRef(null);
  if (!stateRef.current) stateRef.current = createUsbPlacementState();
  const autoOpenedRef = useRef(false);
  stateRef.current = nextUsbPlacementState(stateRef.current, { active, enabled, status });
  const promoted = stateRef.current.promoted;
  useEffect(() => {
    if (!promoted) {
      autoOpenedRef.current = false;
      return;
    }
    if (autoOpenedRef.current) return;
    autoOpenedRef.current = true;
    const header = document.querySelector(`#voice-group-${USB_PROVISION_GROUP_ID} > .voice-group-h`);
    if (header?.getAttribute("aria-expanded") !== "true") {
      setVoiceGroupOpen(USB_PROVISION_GROUP_ID, true, { persist: false });
    }
  }, [promoted]);
  return promoted;
}
