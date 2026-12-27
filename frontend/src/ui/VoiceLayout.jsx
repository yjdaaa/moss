import { requestVoiceGoto } from "../shared/lib/voiceRoutePaths.js";
import React, { createContext, useContext, useEffect, useId, useRef, useState } from "react";
import { ChevronRight, Save } from "lucide-react";
import { readFoldOpen, writeFoldOpen } from "../shared/lib/foldState.js";
import { Button } from "./controls/Button.jsx";
import { Pill } from "./controls/Display.jsx";
import "./voice-layout.css";

// 语音中心的分组与保存栏（UI-3，技术书 §9.5.1 r15）：
// 每个分组折叠时只显示一行摘要，展开后填写；每组一个保存按钮，按钮写明保存对象；
// 没改动时不能点；有改动时分组标题显示“未保存”；保存结果显示在按钮旁。

/** 分组可见性与上报未保存改动的回调。 */
export const VoiceSurfaceVisibleContext = createContext(true);
const VoiceDirtyContext = createContext(() => {});

export function useVoiceSurfaceVisible() {
  return useContext(VoiceSurfaceVisibleContext);
}

function pauseDescendantAudio(container) {
  if (!container || typeof container.querySelectorAll !== "function") return;
  container.querySelectorAll("audio").forEach((el) => {
    try {
      if (!el.paused) el.pause();
    } catch {
      // 忽略释放异常
    }
  });
}

export function VoiceDirtyProvider({ report, children }) {
  return <VoiceDirtyContext.Provider value={report}>{children}</VoiceDirtyContext.Provider>;
}

/** 页面内跳转事件（n69）：别的标签里的“去设置”按钮用它切标签并展开目标分组；只是导航，不改任何设置。 */
const VOICE_SET_GROUP_OPEN_EVENT = "moss:voice-set-group-open";

export function gotoVoiceGroup(tab, group, target = "") {
  requestVoiceGoto({ tab, group, target });
}

/** `persist: false` 只改当前展开状态、不写入本机折叠偏好（程序自动展开 / 收起用，不替用户记住）。 */
export function setVoiceGroupOpen(id, open, { persist = true } = {}) {
  globalThis.dispatchEvent?.(new CustomEvent(VOICE_SET_GROUP_OPEN_EVENT, { detail: { id, open: Boolean(open), persist } }));
}

export function focusVoiceGroup(group, target = "") {
  requestVoiceGoto({ tab: "models", group, target });
}

/** 向页面上报“本分组有未保存改动”；卸载时自动清除。 */
export function useVoiceDirty(dirty) {
  const report = useContext(VoiceDirtyContext);
  const id = useId();
  useEffect(() => {
    report(id, dirty ? "?" : "");
  }, [report, id, dirty]);
  useEffect(() => () => report(id, ""), [report, id]);
}

/**
 * 可折叠分组。`summary` 为折叠时的一行摘要；`dirty` 时标题旁显示“未保存”。
 * 展开状态按 `id` 记在本机（界面偏好）。
 */
export function VoiceGroup({
  id,
  title,
  summary,
  dirty = false,
  defaultOpen = false,
  persistFold = true,
  actionLabel = "",
  tone,
  children,
  label,
  lazy = false,
  unmountOnClose = false,
}) {
  const [open, setOpen] = useState(() => (persistFold ? readFoldOpen(`voice-${id}`, defaultOpen) : Boolean(defaultOpen)));
  const everOpenedRef = useRef(open);
  if (open) everOpenedRef.current = true;
  const bodyRef = useRef(null);
  const parentVisible = useContext(VoiceSurfaceVisibleContext);
  const visible = Boolean(parentVisible && open);
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  useVoiceDirty(dirty);
  useEffect(() => {
    if (!visible) pauseDescendantAudio(bodyRef.current);
  }, [visible]);
  useEffect(() => {
    const onSetOpen = (event) => {
      if (event?.detail?.id !== id) return;
      const wantOpen = Boolean(event.detail.open);
      if (!wantOpen && dirtyRef.current) return;
      setOpen(wantOpen);
      if (persistFold && event.detail.persist !== false) writeFoldOpen(`voice-${id}`, wantOpen);
    };
    globalThis.addEventListener?.(VOICE_SET_GROUP_OPEN_EVENT, onSetOpen);
    return () => globalThis.removeEventListener?.(VOICE_SET_GROUP_OPEN_EVENT, onSetOpen);
  }, [id, persistFold]);
  const toggle = () => {
    setOpen((current) => {
      if (persistFold) writeFoldOpen(`voice-${id}`, !current);
      return !current;
    });
  };
  const sumTone = tone === "ok" || tone === "warn" || tone === "bad" ? ` is-${tone}` : "";
  return (
    <section
      className={`m-vgroup${open ? " is-open" : ""}`}
      id={`voice-group-${id}`}
      data-voice-group={id}
      aria-label={label || title}
    >
      <button
        type="button"
        className="m-vgroup-h"
        data-voice-group-header="true"
        onClick={toggle}
        aria-expanded={open}
      >
        <ChevronRight className="m-vgroup-chev" aria-hidden="true" />
        <span className="m-vgroup-title">{title}</span>
        {dirty && <Pill tone="warn" className="m-vgroup-dirty" data-voice-dirty="true">未保存</Pill>}
        {summary ? <span className={`m-vgroup-sum${sumTone}`} data-voice-group-summary="true">{summary}</span> : null}
        {!open && actionLabel ? <span className="m-vgroup-action" aria-hidden="true">{actionLabel}</span> : null}
      </button>
      <div ref={bodyRef} className="m-vgroup-body" hidden={!open}>
        <VoiceSurfaceVisibleContext.Provider value={visible}>
          {/* lazy：首次展开前不挂载内容；展开过一次后收起只隐藏不卸载（借助 VoiceSurfaceVisibleContext 停轮询且保留未保存草稿） */}
          {(!lazy || everOpenedRef.current) && !(unmountOnClose && !open) && children}
        </VoiceSurfaceVisibleContext.Provider>
      </div>
    </section>
  );
}

/**
 * 保存栏：主按钮“保存{target}”；`blocked` 为不能保存的原因（显示在按钮旁）；
 * `result` = {ok, text, action?: {label, onClick}} 为最近一次保存结果；`saveLabel` 改写主按钮文字（如“保存并测试”）。
 */
export function SaveBar({ id, target, dirty, busy = false, saving = false, blocked = "", primaryOverride = null, saveLabel = "", result, onSave, extra }) {
  const disabled = busy || saving || !dirty || Boolean(blocked);
  const reason = blocked || (!dirty ? "没有需要保存的修改" : "");
  return (
    <div className="m-vsave" data-voice-savebar="true" data-dirty={dirty ? "true" : "false"}>
      {primaryOverride || (
        <Button
          variant="pri"
          onClick={onSave}
          disabled={disabled}
          id={id}
          icon={<Save size={15} aria-hidden="true" />}
          title={reason || `保存${target}`}
        >
          {saving ? "保存中…" : saveLabel || `保存${target}`}
        </Button>
      )}
      {extra}
      {!primaryOverride && dirty && blocked ? <span className="m-vsave-muted">{blocked}</span> : null}
      {result ? (
        <span className={result.ok ? "m-vsave-ok" : "m-vsave-bad"} role={result.ok ? "status" : "alert"}>
          {result.ok ? "✓ " : ""}
          {result.text}
          {result.action ? (
            <Button variant="sec" size="sm" onClick={result.action.onClick} disabled={busy}>
              {result.action.label}
            </Button>
          ) : null}
        </span>
      ) : null}
    </div>
  );
}
