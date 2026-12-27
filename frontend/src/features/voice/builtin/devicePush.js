import { useCallback, useEffect, useRef, useState } from "react";
import { showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";

// 设备推送（唤醒词、全屏画风、固件）的共用逻辑（2026-12-04 n213 ④：推送入口收拢到“已连接设备”每台的操作里）。
// 每台推送前仍弹出这一台自己的确认框（技术书 NV17 / safety.md §4：逐台确认，不批量静默推送）；
// 唤醒词卡的“推送到小智”只是把设备一台一台排队，每台各问一次。

const WITH_SCREEN_KEY = "moss_voice_wake_with_screen";
const WITH_SCREEN_EVENT = "moss:voice-wake-with-screen";

/** “推送唤醒词时同时刷入全屏画风”的界面偏好（只存本机，默认开；只对报了彩屏分辨率的设备生效）。 */
export function readWakeWithScreen(storage = globalThis.localStorage) {
  try {
    return storage?.getItem(WITH_SCREEN_KEY) !== "0";
  } catch {
    return true;
  }
}

export function writeWakeWithScreen(on, storage = globalThis.localStorage) {
  try {
    storage?.setItem(WITH_SCREEN_KEY, on ? "1" : "0");
  } catch {
    // 只影响下次打开时的默认值
  }
  globalThis.dispatchEvent?.(new CustomEvent(WITH_SCREEN_EVENT));
}

export function useWakeWithScreen() {
  const [on, setOn] = useState(() => readWakeWithScreen());
  useEffect(() => {
    const sync = () => setOn(readWakeWithScreen());
    globalThis.addEventListener?.(WITH_SCREEN_EVENT, sync);
    return () => globalThis.removeEventListener?.(WITH_SCREEN_EVENT, sync);
  }, []);
  const set = useCallback((next) => {
    writeWakeWithScreen(next);
    setOn(Boolean(next));
  }, []);
  return [on, set];
}

// 唤醒词卡有未保存的修改时，每台设备行里的“推送自定义唤醒词”推的是上次保存的词，与卡里显示的不一致，
// 所以由卡广播“草稿待保存”，设备行据此禁用并提示先保存。只在本窗口内存里，不落盘。
const WAKE_DRAFT_EVENT = "moss:voice-wake-draft-pending";
let wakeDraftPending = false;

export function isWakeDraftPending() {
  return wakeDraftPending;
}

export function setWakeDraftPending(on) {
  const next = Boolean(on);
  if (next === wakeDraftPending) return;
  wakeDraftPending = next;
  globalThis.dispatchEvent?.(new CustomEvent(WAKE_DRAFT_EVENT));
}

export function useWakeDraftPending() {
  const [on, setOn] = useState(() => wakeDraftPending);
  useEffect(() => {
    const sync = () => setOn(wakeDraftPending);
    globalThis.addEventListener?.(WAKE_DRAFT_EVENT, sync);
    sync();
    return () => globalThis.removeEventListener?.(WAKE_DRAFT_EVENT, sync);
  }, []);
  return on;
}

export const WAKE_DRAFT_PENDING_HINT = "先保存唤醒词再推送：卡里有没保存的修改，这里只会推上次保存的词。";

/** 读取唤醒词状态（含在线可推送的设备）；`enabled` 为 false 时不查询、不轮询。 */
export function useWakewordStatus(enabled, intervalMs = 5000) {
  const [data, setData] = useState(null);
  const [error, setError] = useState("");
  const mountedRef = useRef(true);
  const pollSeqRef = useRef(0);
  const inFlightRef = useRef(false);
  const refresh = useCallback(async (fromPoll = false) => {
    if (fromPoll && inFlightRef.current) return null;
    const seq = ++pollSeqRef.current;
    inFlightRef.current = true;
    try {
      const next = await voiceApi.wakewordStatus();
      if (!mountedRef.current || seq !== pollSeqRef.current) return null;
      setData(next);
      setError("");
      return next;
    } catch (e) {
      if (mountedRef.current && seq === pollSeqRef.current) setError(e?.message || String(e));
      return null;
    } finally {
      if (seq === pollSeqRef.current) inFlightRef.current = false;
    }
  }, []);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
    };
  }, []);
  useEffect(() => {
    if (!enabled) return undefined;
    void refresh(false);
    const timer = setInterval(() => {
      if (!document.hidden) void refresh(true);
    }, intervalMs);
    return () => {
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      clearInterval(timer);
    };
  }, [enabled, intervalMs, refresh]);
  return { data, error, refresh, setData };
}

/** 一键刷入画风包时沿用这台上次推送的唤醒词（没推过自定义的按“你好小智”）。 */
export function quickPackTarget(device, word) {
  return device?.wake_target === "custom" && word ? "custom" : "default";
}

/** 这台设备该怎么推唤醒词：是否带全屏画风，以及确认框正文。 */
export function wakePushPlan({ device, target, withScreen, forceScreen = false, word, base }) {
  const name = device.name || device.device_id;
  const screen = Boolean((forceScreen || withScreen) && Array.isArray(device.screen_pack_size));
  const what =
    (target === "custom" ? `唤醒词“${word?.text}”（拼音 ${word?.command}）` : "官方唤醒词“你好小智”") + (screen ? "和 MOSS 全屏画风" : "");
  const message =
    `把${what}推送给设备 ${name}？\n` +
    (screen
      ? `全屏画风按这台的屏幕 ${device.screen_pack_size[0]}×${device.screen_pack_size[1]} 和当前画风生成：对话、雕刻、审批、听歌画面铺满整屏一直显示；顶部“聆听中”等状态字由固件显示，改不了。\n`
      : device.screen_pack
        ? "这次不带全屏画风：装好后屏幕回到官方表情。\n"
        : "") +
    (target === "custom" && device.camera ? "这台带摄像头：自定义唤醒词比“你好小智”多占约 2.5 MB 内存，可能拍不了照；拍不了时回来点「恢复“你好小智”」。\n" : "") +
    "设备会立即重启，开机后自己下载资源包并写入闪存的资源分区，屏幕会显示下载进度，期间不要断电。" +
    (base ? "会保留基础资源包里的字体、表情和背景。" : "未导入基础资源包：会自动附带 MOSS 内置 6,845 常用中文字库。") +
    "\n只支持 ESP32-S3、16 MB 闪存、小智固件 2.0.2 以上（v2 分区表）的设备；不满足时设备会拒收，原有内容不变。" +
    "下载中途断电会让资源分区失效（字体和唤醒词暂时缺失），设备连上后重新推送一次即可恢复。下载地址 30 分钟内有效。";
  return { name, screen, message };
}

export function wakePushDoneText({ name, screen, target, next, word }) {
  return `已发送：${name} 正在重启并下载资源包（${((next?.pushed?.size || 0) / 1048576).toFixed(1)} MB${screen ? "，含全屏画风" : ""}）。下载完会显示“已刷全屏画风”，之后上电就是全屏画面；装好后对它说“${target === "custom" ? word?.text : "你好小智"}”试试。`;
}

/**
 * 给一台设备推唤醒词（可含全屏画风）：先弹这一台自己的确认框，确认后才调用后端。
 * 取消返回 null；成功返回 `{ name, screen, target, next, text }`；接口失败直接抛出由调用方显示。
 */
export async function pushWakeWordToDevice({ device, target, withScreen, forceScreen = false, word, base }) {
  const plan = wakePushPlan({ device, target, withScreen, forceScreen, word, base });
  const ok = await showConfirm(plan.message, { title: "推送唤醒词？", tone: "warning", danger: true, confirmText: "确认推送这一台" });
  if (!ok) return null;
  const next = await voiceApi.wakewordManage({ action: "push", device_id: device.device_id, target, confirmed: true, screen_pack: plan.screen });
  return { name: plan.name, screen: plan.screen, target, next, text: wakePushDoneText({ name: plan.name, screen: plan.screen, target, next, word }) };
}

export function firmwareOfferText(artifact, device, offerHours = 24) {
  return (
    `把固件 ${artifact.version}${artifact.project ? `（${artifact.project}）` : ""} 推送给设备 ${device.name || device.device_id}（型号 ${device.model || "未知"}，当前 ${device.firmware_version || "未知"}）？\n` +
    `SHA-256：${artifact.sha256}\n设备下次开机检查更新时会自动下载并刷写，期间不要断电。固件与板子型号不符可能导致设备无法启动，需要串口重刷。推送 ${offerHours} 小时内有效。`
  );
}

/** 给一台设备推固件：先弹这一台自己的确认框（默认焦点在取消）。取消返回 null，成功返回后端返回的固件状态。 */
export async function offerFirmwareToDevice({ device, artifact, offerHours = 24 }) {
  const ok = await showConfirm(firmwareOfferText(artifact, device, offerHours), {
    title: "推送固件？",
    tone: "warning",
    danger: true,
    defaultFocus: "cancel",
    confirmText: "确认推送这一台",
  });
  if (!ok) return null;
  return (await voiceApi.firmwareManage({ action: "offer", device_id: device.device_id, sha256: artifact.sha256, confirmed: true })) || {};
}

export const FIRMWARE_OFFERED_TEXT = "已推送：请重启这台设备，它开机检查更新时会自动升级";
