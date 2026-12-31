import { useCallback, useEffect, useRef, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { WAKE_WORD_PRESETS, normalizeWakeCommand, wakeWordDraftError } from "../../shared/voice/voiceState.js";
import { pushWakeWordToDevice, useWakeWithScreen } from "./builtin/devicePush.js";
import { useVoiceDirty, useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";

export function useWakeWord(deviceId) {
  const [data, setData] = useState(null);
  const [draft, setDraft] = useState(null);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [withScreen] = useWakeWithScreen();
  const [advOpen, setAdvOpen] = useState(false);
  const advAutoRef = useRef(false);
  const [toPinyin, setToPinyin] = useState(null);
  const mountedRef = useRef(true);
  const pollSeqRef = useRef(0);
  const inFlightRef = useRef(false);

  const refresh = useCallback(async (resetDraft = false, fromPoll = false) => {
    if (fromPoll && inFlightRef.current) return;
    const seq = ++pollSeqRef.current;
    inFlightRef.current = true;
    try {
      const next = await voiceApi.wakewordStatus();
      if (!mountedRef.current || seq !== pollSeqRef.current) return;
      setData(next);
      setDraft((old) => (resetDraft || !old ? { ...next.word } : old));
      setError("");
    } catch (e) {
      if (mountedRef.current && seq === pollSeqRef.current) setError(e.message);
    } finally {
      if (seq === pollSeqRef.current) inFlightRef.current = false;
    }
  }, []);

  useEffect(() => {
    let live = true;
    import("./wakePinyin.js").then((mod) => { if (live) setToPinyin(() => mod.wakeTextToPinyin); }).catch(() => {});
    return () => { live = false; };
  }, []);

  useEffect(() => {
    if (!draft || advAutoRef.current) return;
    advAutoRef.current = true;
    const command = normalizeWakeCommand(draft.command);
    if (command !== "ni hao xiao zhi" && !WAKE_WORD_PRESETS.some((preset) => preset.command === command)) setAdvOpen(true);
  }, [draft]);

  const surfaceVisible = useVoiceSurfaceVisible();
  const surfaceVisibleRef = useRef(surfaceVisible);
  surfaceVisibleRef.current = surfaceVisible;
  const loadedRef = useRef(false);
  const wasVisibleRef = useRef(surfaceVisible);

  useEffect(() => {
    mountedRef.current = true;
    loadedRef.current = true;
    void refresh(true, false);
    return () => {
      mountedRef.current = false;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
    };
  }, [refresh]);

  useEffect(() => {
    if (!surfaceVisible) {
      wasVisibleRef.current = false;
      return undefined;
    }
    const justBecameVisible = !wasVisibleRef.current;
    wasVisibleRef.current = true;
    if (justBecameVisible && loadedRef.current && !document.hidden) void refresh(false, true);
    const timer = setInterval(() => {
      if (!document.hidden && surfaceVisibleRef.current) void refresh(false, true);
    }, 5000);
    const onVisibility = () => {
      if (!document.hidden && surfaceVisibleRef.current && loadedRef.current) void refresh(false, true);
    };
    const canListenDoc = typeof document !== "undefined" && typeof document.addEventListener === "function";
    if (canListenDoc) document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(timer);
      if (canListenDoc) document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [surfaceVisible, refresh]);

  const run = async (work, done) => {
    setBusy(true); setError(""); setMessage("");
    try {
      const next = await work();
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      if (!mountedRef.current) return null;
      if (next) setData(next);
      if (done) setMessage(typeof done === "function" ? done(next) : done);
      return next;
    } catch (e) {
      if (mountedRef.current) setError(e.message);
      return null;
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const saved = data?.word;
  const dirty = Boolean(draft && saved) && (draft.text !== saved.text || normalizeWakeCommand(draft.command) !== saved.command || Number(draft.threshold) !== saved.threshold);
  useVoiceDirty(dirty);
  const draftError = draft ? wakeWordDraftError(draft) : "";
  const pushToDevices = async (target, word, devicesNow) => {
    const queue = devicesNow.filter((device) => device.supported && (!deviceId || device.device_id === deviceId));
    const pushed = [];
    let skipped = 0;
    let failure = "";
    for (const device of queue) {
      if (!mountedRef.current) break;
      try {
        const result = await pushWakeWordToDevice({ device, target, withScreen, word, base: data?.base });
        if (result) pushed.push(result);
        else skipped += 1;
      } catch (e) {
        failure = `${device.name || device.device_id} 推送失败：${e?.message || e}`;
        break;
      }
    }
    return { queued: queue.length, pushed, skipped, failure };
  };

  const summarize = (lead, { queued, pushed, skipped, failure }) => {
    if (failure) setError(failure);
    if (queued === 0) return lead;
    const parts = [];
    if (pushed.length) parts.push(`已发送给 ${pushed.map((item) => item.name).join("、")}：设备正在重启并下载资源包${pushed.some((item) => item.screen) ? "（含全屏画风）" : ""}，期间不要断电`);
    if (skipped) parts.push(`${skipped} 台没确认，已跳过`);
    return [lead, ...parts].filter(Boolean).join("；");
  };

  const apply = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      let savedWord = null;
      if (dirty) {
        const savedNext = await voiceApi.wakewordManage({ action: "save", text: draft.text, command: draft.command, threshold: Number(draft.threshold) });
        if (!mountedRef.current) return;
        if (savedNext) { setData(savedNext); setDraft({ ...savedNext.word }); savedWord = savedNext.word; }
      }
      const fresh = await voiceApi.wakewordStatus();
      if (!mountedRef.current) return;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      setData(fresh);
      const word = savedWord || fresh.word;
      const lead = dirty ? `已保存唤醒词“${word.text}”` : "";
      const outcome = await pushToDevices("custom", word, Array.isArray(fresh.devices) ? fresh.devices : []);
      if (!mountedRef.current) return;
      const text = outcome.queued === 0
        ? `${lead || `唤醒词“${word.text}”已保存`}；现在没有在线可推送的设备，设备上线后在“已连接设备”里推送`
        : summarize(lead, outcome);
      setMessage(text);
      await refresh(false);
    } catch (e) {
      if (mountedRef.current) setError(e?.message || String(e));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const restoreDefault = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      const fresh = await voiceApi.wakewordStatus();
      if (!mountedRef.current) return;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      setData(fresh);
      const outcome = await pushToDevices("default", fresh.word, Array.isArray(fresh.devices) ? fresh.devices : []);
      if (!mountedRef.current) return;
      setMessage(outcome.queued === 0 ? "现在没有在线可推送的设备" : summarize("", outcome));
      await refresh(false);
    } catch (e) {
      if (mountedRef.current) setError(e?.message || String(e));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const importBase = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      const summary = await voiceApi.wakewordImportBase();
      if (summary) setMessage(`已导入基础资源包：${summary.files} 个文件${summary.text_font ? `，字体 ${summary.text_font}` : ""}${summary.emoji_count ? `，${summary.emoji_count} 个表情` : ""}`);
      await refresh(false);
    } catch (e) { setError(e.message); } finally { setBusy(false); }
  };

  const clearBase = async () => {
    if (!(await showConfirm("移除基础资源包？之后推送时将改用 MOSS 内置 6,845 常用中文字库（同时刷入全屏画风时含全屏场景，否则回到官方默认表情），已刷设备的资源指纹会自动标记为待更新。", { title: "移除基础资源包", danger: true, confirmText: "移除" }))) return;
    await run(() => voiceApi.wakewordManage({ action: "clear_base", confirmed: true }), "已移除基础资源包");
  };

  const devices = Array.isArray(data?.devices) ? data.devices : [];
  const pushable = devices.filter((device) => device.supported);
  const hasColorScreen = devices.some((device) => Array.isArray(device.screen_pack_size));
  const base = data?.base;

  return {
    data, draft, setDraft, error, message, busy, withScreen, advOpen, setAdvOpen, toPinyin, saved,
    dirty, draftError, apply, restoreDefault, importBase, clearBase, devices, pushable,
    hasColorScreen, base,
  };
}
