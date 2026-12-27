import React, { useCallback, useEffect, useRef, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { WAKE_WORD_PRESETS, applyWakeText, normalizeWakeCommand, wakeWordDraftError } from "../../shared/voice/voiceState.js";
import { pushWakeWordToDevice, setWakeDraftPending, useWakeWithScreen } from "./builtin/devicePush.js";
import { gotoVoiceGroup, useVoiceDirty, useVoiceSurfaceVisible } from "../../components/VoiceLayout.jsx";

// n61 设备唤醒词（2026-11-06 用户决定：唤醒词改为 MOSS，并能在设置里修改）。
// 唤醒词由小智设备自己识别；MOSS 生成资源包，逐台确认后让设备重启、自己下载写入资源分区。
// n213 ④⑤（2026-12-04）：选词、保存、推送合成一步“推送到小智”（先保存，再逐台各确认一次）；显示文字 / 拼音 / 阈值收进“高级”；
// 每台设备的单独推送与全屏画风在“已连接设备”每台的操作里，“同时刷入全屏画风”在“副屏预览”里设置，本卡只管唤醒词。
export function useWakeWord(deviceId) {
  const [data, setData] = useState(null);
  const [draft, setDraft] = useState(null);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  // n70 推送时默认一并刷入 MOSS 全屏画风（只对报了彩屏分辨率的设备生效）；开关在“副屏预览”里（n213）
  const [withScreen] = useWakeWithScreen();
  const [advOpen, setAdvOpen] = useState(false);
  const advAutoRef = useRef(false);
  // 2026-11-23 显示文字 → 拼音（按词组判断多音字），词库按需加载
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
  // 已保存的是预设与官方“你好小智”之外的自定义词时，默认就展开“高级”，免得看不到正在应用的是什么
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
    if (justBecameVisible && loadedRef.current && !document.hidden) {
      void refresh(false, true);
    }
    const timer = setInterval(() => {
      if (!document.hidden && surfaceVisibleRef.current) void refresh(false, true);
    }, 5000);
    const onVisibility = () => {
      if (!document.hidden && surfaceVisibleRef.current && loadedRef.current) {
        void refresh(false, true);
      }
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
  // 告诉“已连接设备”每台的推送面板：这里有没保存的修改，别推旧词；卸载时清掉
  useEffect(() => {
    setWakeDraftPending(dirty);
  }, [dirty]);
  useEffect(() => () => setWakeDraftPending(false), []);
  /**
   * 把设备一台一台排队推送：每台各弹一次自己的确认框（取消只跳过这一台），确认后才发送；
   * 接口出错就停在这一台，已推送的不受影响。全屏画风按“副屏预览”里的开关决定是否同时刷入。
   */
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
  /** 「推送到小智」：先保存（有改动时），再对每台在线设备逐台确认推送。 */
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
  /** 「恢复“你好小智”」：对每台在线设备逐台确认后推官方唤醒词，不改已保存的唤醒词。 */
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

export default function VoiceWakeWordCard() {
  const {
    data, draft, setDraft, error, message, busy, withScreen, advOpen, setAdvOpen, toPinyin, saved,
    dirty, draftError, apply, restoreDefault, importBase, clearBase, devices, pushable,
    hasColorScreen, base,
  } = useWakeWord();
  const presetActive = (preset) => draft && normalizeWakeCommand(draft.command) === preset.command;
  const suggested = draft && toPinyin ? toPinyin(draft.text) : "";
  const canRegenerate = Boolean(suggested) && suggested !== normalizeWakeCommand(draft?.command);
  const unsupportedNotes = devices
    .filter((device) => !device.supported)
    .map((device) => `${device.name || device.device_id}：${device.tools_loading ? "正在读取设备能力…" : "固件不支持在线更新资源包（需要小智固件 2.0.2 以上、v2 分区表）"}`);
  let applyHint = "";
  if (!data?.running) applyHint = "内置语音服务未运行：只能保存，推送要等服务运行、设备在线。";
  else if (pushable.length === 0) applyHint = dirty ? "没有在线可推送的设备：会只保存，设备上线后在“已连接设备”里推送。" : "没有在线可推送的设备。";
  else applyHint = `${dirty ? "会先保存，再" : "已保存，会"}逐台确认推送到 ${pushable.length} 台在线设备：${pushable.map((device) => device.name || device.device_id).join("、")}。`;
  return (
    <section className="voice-card wakeword-card" id="voice-wakeword-card">
      <p className="wakeword-intro">
        唤醒词由小智设备自己识别。选好唤醒词后点「推送到小智」：先保存，再逐台确认推送，设备会重启，开机后自己下载新的唤醒模型写入闪存。随时可以恢复“你好小智”。
      </p>
      {error && <p className="wakeword-banner wakeword-banner--bad" role="alert">{error}</p>}
      {message && <p className="wakeword-banner" role="status">{message}</p>}

      <div className="wakeword-step">
        <div className="wakeword-step-head">
          <div>
            <h3>选择唤醒词</h3>
          </div>
          {saved && <span className="wakeword-current">已保存：<b>{saved.text}</b></span>}
        </div>
        <div className="wakeword-presets" role="group" aria-label="唤醒词预设">
          {WAKE_WORD_PRESETS.map((preset) => (
            <button key={preset.command} className="wakeword-preset" type="button" disabled={busy || !draft}
              aria-pressed={presetActive(preset) ? "true" : "false"}
              onClick={() => setDraft((old) => ({ ...old, text: preset.text, command: preset.command }))}>
              <strong>{preset.text}</strong>
              <small className="mono">{preset.command}</small>
            </button>
          ))}
        </div>
        {draft && (
          <>
            <details className="wakeword-advanced" id="voice-wakeword-advanced" open={advOpen} onToggle={(event) => setAdvOpen(event.currentTarget.open)}>
              <summary>高级：自定义文字、拼音与灵敏度</summary>
              <div className="wakeword-fields">
                <label className="wakeword-field">
                  <span>显示文字</span>
                  <input className="text-input" id="voice-wakeword-text" maxLength={16} value={draft.text}
                    onChange={(event) => { const text = event.target.value; setDraft((old) => applyWakeText(old, text, toPinyin)); }} />
                </label>
                <label className="wakeword-field">
                  <span>拼音</span>
                  <input className="text-input mono" id="voice-wakeword-command" value={draft.command} placeholder="ni hao mo si"
                    onChange={(event) => setDraft((old) => ({ ...old, command: event.target.value }))} />
                  <small>
                    按显示文字自动生成，读错了直接改；音节用空格隔开，不带声调
                    {canRegenerate && (
                      <button className="wakeword-regenerate" type="button" id="voice-wakeword-regenerate" disabled={busy}
                        onClick={() => setDraft((old) => ({ ...old, command: suggested }))}>
                        按文字重新生成（<span className="mono">{suggested}</span>）
                      </button>
                    )}
                  </small>
                </label>
              </div>
              <label className="wakeword-field wakeword-threshold">
                <span>灵敏度阈值 <b className="mono">{Number(draft.threshold).toFixed(2)}</b></span>
                <input type="range" id="voice-wakeword-threshold" min="0.05" max="0.95" step="0.01" value={draft.threshold}
                  onChange={(event) => setDraft((old) => ({ ...old, threshold: Number(event.target.value) }))} />
                <span className="wakeword-threshold-ends" aria-hidden="true"><small>更容易唤醒</small><small>默认 0.20</small><small>更少误唤醒</small></span>
              </label>
              <p className="wakeword-tip">MOSS 按中文读作“莫斯”（mo si）。唤醒词 3～6 个音节最好，“你好 MOSS”比单独“MOSS”更不容易误唤醒；误唤醒多就把阈值调高一点。</p>
            </details>
            {draftError && <p className="wakeword-banner wakeword-banner--bad" role="alert">{draftError}</p>}
            <div className="wakeword-actions">
              <button className="btn btn-hud-primary" type="button" id="voice-wakeword-apply"
                disabled={busy || Boolean(draftError) || (!dirty && pushable.length === 0)} onClick={apply}>推送到小智</button>
              <button className="btn btn-ghost" type="button" id="voice-wakeword-restore"
                disabled={busy || pushable.length === 0} onClick={restoreDefault}>恢复“你好小智”</button>
              <span className="voice-muted" id="voice-wakeword-apply-hint">{applyHint}</span>
            </div>
            {unsupportedNotes.length > 0 && (
              <p className="voice-muted" id="voice-wakeword-unsupported">不能推送：{unsupportedNotes.join("；")}</p>
            )}
            {hasColorScreen && (
              <p className="voice-muted" id="voice-wakeword-screen-note">
                彩屏小智{withScreen ? "会同时刷入" : "不会刷入"} MOSS 全屏画风，在“副屏预览”里设置。
                <button type="button" className="voice-link-btn" onClick={() => gotoVoiceGroup("devices", "screen-preview", "voice-screen-pack-with-wake")}>去设置</button>
              </p>
            )}
            <p className="voice-muted">只推某一台、或只刷全屏画风 / 固件：到上面“已连接设备”那一行点「推送…」。需要 ESP32-S3、16 MB 闪存、小智固件 2.0.2 以上；推送期间不要断电。</p>
          </>
        )}
      </div>

      <details className="wakeword-advanced">
        <summary>高级：基础资源包（可选）{base ? " · 已导入" : ""}</summary>
        {base ? (
          <p>已导入：{base.files} 个文件，{(base.size / 1048576).toFixed(1)} MB{base.text_font ? ` · 字体 ${base.text_font}` : ""}{base.emoji_count ? ` · ${base.emoji_count} 个表情` : ""}{base.wake_word ? ` · 原唤醒词 ${base.wake_word}` : ""}。推送时保留这些，只换唤醒词；换包或移除后 MOSS 会按内容指纹自动识别待同步设备。</p>
        ) : (
          <p>未导入时，推送会自动附带 MOSS 内置 6,845 常用中文字库（同时刷入全屏画风时含全屏场景，否则用官方默认表情）。想换自定义字体、表情或背景，可先用小智官方网页生成器（xiaozhi-assets-generator）导出 assets.bin 再导入，导入后会自动按内容指纹提示更新。</p>
        )}
        <div className="wakeword-actions">
          <button className="btn btn-ghost" type="button" disabled={busy} onClick={importBase}>导入资源包…</button>
          {base && <button className="btn btn-ghost" type="button" disabled={busy} onClick={clearBase}>移除</button>}
        </div>
      </details>
    </section>
  );
}
