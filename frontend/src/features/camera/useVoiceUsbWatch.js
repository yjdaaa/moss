import { useCallback, useEffect, useRef, useState } from "react";
import { showConfirm } from "../../ui/appDialog.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import { partitionExternalUsbDevices, voiceCameraPermissionView, voiceErrorText, voiceUsbPending } from "../../shared/voice/voiceState.js";

const WATCH_MS = 2500;
const DECLINED_KEY = "moss_voice_usb_declined";
const DECLINED_MAX = 16;

// 站点存储被禁用时读取本身就抛 SecurityError；那时只在本次打开页面期间记得
function readDeclined() {
  try {
    const list = JSON.parse(globalThis.localStorage.getItem(DECLINED_KEY) || "[]");
    return Array.isArray(list) ? list.filter((id) => typeof id === "string") : [];
  } catch (_error) {
    return [];
  }
}

function writeDeclined(list) {
  try {
    globalThis.localStorage.setItem(DECLINED_KEY, JSON.stringify(list));
  } catch (_error) {
    // 同上：存不下时下次进页面会再问一次
  }
}

/**
 * 「给小智用」的 USB 已打开、但还没有可用的那台时，盯着有没有插上（n254）。
 * 只读设备列表，不亮灯也不弹系统授权；唯一一台外置且没拒绝过才主动问一次，用户允许后才绑定。
 * `access` 来自 `useVoiceCameraAccess`，为 `null` 时什么都不做。
 */
export function useVoiceUsbWatch(access) {
  const [result, setResult] = useState(null);
  const [declined, setDeclined] = useState(readDeclined);
  const [note, setNote] = useState(null);
  const mountedRef = useRef(true);
  // 本次插上已经问过的编号：系统授权没拿到或保存失败时不连着弹，拔掉再插才重新问
  const askedRef = useRef(new Set());

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const check = useCallback(async () => {
    const next = await voiceApi.voiceCameraDevices().catch((error) => ({ error: voiceErrorText(error) }));
    if (!mountedRef.current) return next;
    if (!next.error) {
      const present = new Set(partitionExternalUsbDevices(next.devices).external.map((item) => item.id));
      askedRef.current = new Set([...askedRef.current].filter((id) => present.has(id)));
    }
    setResult(next);
    return next;
  }, []);

  const enabled = Boolean(access?.cameras.usb_enabled);
  const pending = access ? voiceUsbPending(access.cameras, result, declined) : null;
  // 选定的那台插着就不用一直盯，页面重新可见或系统报设备变化时再看一眼
  const settled = enabled && result !== null && pending === null;

  // 收进托盘时 `document.hidden` 不一定变；Rust 重新显示主窗口后会给它焦点，以此恢复
  const inTrayRef = useRef(false);
  useEffect(() => {
    if (!enabled) return undefined;
    const tray = listenWindowHidden(() => { inTrayRef.current = true; });
    return tray.stop;
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return undefined;
    let inflight = false;
    const tick = async () => {
      if (document.hidden || inTrayRef.current || inflight) return;
      inflight = true;
      await check();
      inflight = false;
    };
    const onVisibility = () => {
      if (!document.hidden) inTrayRef.current = false;
      void tick();
    };
    const onFocus = () => {
      if (inTrayRef.current) onVisibility();
    };
    if (!settled) void tick();
    const timer = settled ? 0 : setInterval(tick, WATCH_MS);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    navigator.mediaDevices?.addEventListener?.("devicechange", tick);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
      navigator.mediaDevices?.removeEventListener?.("devicechange", tick);
    };
  }, [enabled, settled, check]);

  const say = useCallback((tone, text) => {
    if (mountedRef.current) setNote({ tone, text });
  }, []);
  const clearNote = useCallback(() => setNote(null), []);
  const forgetDeclined = useCallback(() => {
    askedRef.current.clear();
    setDeclined([]);
    writeDeclined([]);
  }, []);

  /** 只在用户点了「允许」之后调用；拿不到权限时说明原因并返回 `false`。 */
  const requestPermission = async () => {
    const { permission } = await voiceApi.voiceCameraRequestPermission().catch(() => ({}));
    if (permission === "authorized") return true;
    say("bad", `没有打开：${voiceCameraPermissionView(permission).guide || "还没有拿到系统的摄像头权限。"}`);
    return false;
  };

  /** 确认、授权并绑定这一台；返回是否已绑定，`onDecline` 只在用户点了不允许时调用。 */
  const bind = async (device, permission, title, onDecline) => {
    const { id, name } = device;
    askedRef.current.add(id);
    const needsPermission = permission !== "authorized";
    const ok = await showConfirm(
      `你让小智看东西时，它会用「${name}」拍一张，交给当前的看图模型；MOSS 收进托盘时也可以，拍完马上关灯。照片只在内存里，不存盘。电脑内置摄像头始终不会用。${needsPermission ? "\n\n接下来系统会问是否允许 MOSS 使用摄像头。" : ""}`,
      { title, tone: "warning", confirmText: "允许" },
    );
    if (!mountedRef.current) return false;
    if (!ok) {
      onDecline?.();
      return false;
    }
    if (needsPermission && !(await requestPermission())) return false;
    if (!mountedRef.current) return false;
    try {
      await access.save({ usb_enabled: true, usb_device_id: id, usb_device_name: name });
      say("ok", "已允许小智用这个摄像头");
      return true;
    } catch (error) {
      say("bad", `没有打开：${voiceErrorText(error)}`);
      return false;
    }
  };

  const candidate = pending?.candidate || null;
  const latest = useRef(null);
  latest.current = () => access.run(() => bind(candidate, result.permission, `检测到「${candidate.name}」，给小智用吗？`, () => {
    const list = [...declined.filter((id) => id !== candidate.id), candidate.id].slice(-DECLINED_MAX);
    setDeclined(list);
    writeDeclined(list);
  }));
  const candidateId = candidate?.id || "";
  const busy = Boolean(access?.busy);
  useEffect(() => {
    if (candidateId && !busy && !askedRef.current.has(candidateId)) void latest.current();
  }, [candidateId, busy]);

  return { pending, note, clearNote, check, bind, requestPermission, forgetDeclined };
}
