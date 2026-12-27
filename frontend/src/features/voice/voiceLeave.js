import { useLayoutEffect } from "react";
import { showAlert, showConfirm } from "../../ui/appDialog.js";

const guards = new Map();
let asking = false;

export function useVoiceLeaveGuard(reason, locked = false) {
  useLayoutEffect(() => {
    if (!reason) return;
    const unload = (event) => {
      event.preventDefault();
      event.returnValue = "";
    };
    guards.set(unload, { reason, locked });
    window.addEventListener("beforeunload", unload);
    return () => {
      guards.delete(unload);
      window.removeEventListener("beforeunload", unload);
    };
  }, [reason, locked]);
}

export function voiceLeavePending() {
  return guards.size > 0;
}

export async function allowVoiceLeave() {
  if (asking) return false;
  asking = true;
  try {
    const lock = [...guards.values()].find((entry) => entry.locked);
    if (lock) {
      await showAlert(lock.reason, { title: "请稍等" });
      return false;
    }
    const ok = await showConfirm([...guards.values()].map((entry) => entry.reason).join("\n"), {
      title: "放弃没保存的修改？", confirmText: "放弃并离开", danger: true, defaultFocus: "cancel",
    });
    return ok && ![...guards.values()].some((entry) => entry.locked);
  } finally {
    asking = false;
  }
}
