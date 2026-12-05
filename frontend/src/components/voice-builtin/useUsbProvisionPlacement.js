import { useEffect, useRef } from "react";
import { shouldPromoteUsbProvision } from "../../voiceState.js";
import { setVoiceGroupOpen } from "../VoiceLayout.jsx";

export const USB_PROVISION_GROUP_ID = "device-usb-provision";

/**
 * 设备标签里「USB 一键配网写地址」排在哪（2026-12-05 用户确认）：还没有任何设备连过（含已撤销）时，
 * 新用户的第一步就是它，所以提到“已连接设备”之后并自动展开；有设备连过后回到末尾、收起。
 *
 * 配网途中设备会连上、设备表随之变化，所以排位只在进入设备标签（或页面重新加载）时重新判定，
 * 之后锁住不动，不让正在填的配网卡片被挪走。自动展开 / 收起不写入折叠偏好。
 * 返回 true 表示当前应排第二位。
 */
export function useUsbProvisionPlacement({ active, enabled, status }) {
  const promotedRef = useRef(false);
  const wasActiveRef = useRef(false);
  const autoOpenedRef = useRef(false);
  const noHistory = shouldPromoteUsbProvision(status);
  if (!enabled) {
    promotedRef.current = false;
  } else if (active && !wasActiveRef.current) {
    promotedRef.current = noHistory;
  } else if (active && noHistory) {
    promotedRef.current = true;
  }
  wasActiveRef.current = Boolean(active);
  const promoted = promotedRef.current;
  useEffect(() => {
    if (promoted && !autoOpenedRef.current) {
      const header = document.querySelector(`#voice-group-${USB_PROVISION_GROUP_ID} > .voice-group-h`);
      if (header?.getAttribute("aria-expanded") !== "true") {
        setVoiceGroupOpen(USB_PROVISION_GROUP_ID, true, { persist: false });
        autoOpenedRef.current = true;
      }
    } else if (!promoted && autoOpenedRef.current) {
      setVoiceGroupOpen(USB_PROVISION_GROUP_ID, false, { persist: false });
      autoOpenedRef.current = false;
    }
  }, [promoted]);
  return promoted;
}
