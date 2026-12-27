import React, { useContext, useEffect, useRef, useState } from "react";
import { ChevronRight, Save } from "lucide-react";
import { Button } from "../../../ui/index.js";
import { VoiceSurfaceVisibleContext, useVoiceDirty } from "../../../ui/VoiceLayout.jsx";
import { readFoldOpen, writeFoldOpen } from "../../../shared/lib/foldState.js";
import "./builtinModels.css";

const VOICE_SET_GROUP_OPEN_EVENT = "moss:voice-set-group-open";

function pauseDescendantAudio(container) {
  if (!container || typeof container.querySelectorAll !== "function") return;
  container.querySelectorAll("audio").forEach((el) => {
    try {
      if (!el.paused) el.pause();
    } catch {
      // 忽略音频释放异常
    }
  });
}

/**
 * 版本三可折叠模型分组：唯一外框、大白话摘要、未保存提示、可见性透传与跳转展开兼容。
 * 保留 `id="voice-group-${id}"` 与 `moss:voice-set-group-open` 行为契约，零旧样式类名。
 */
export function ModelSectionGroup({
  id,
  title,
  summary,
  dirty = false,
  defaultOpen = false,
  persistFold = true,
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

  return (
    <section
      className={`m-vm-group${open ? " is-open" : ""}`}
      id={`voice-group-${id}`}
      data-model-group={id}
      aria-label={label || title}
    >
      <button
        type="button"
        className="m-vm-group-h"
        data-group-toggle="true"
        onClick={toggle}
        aria-expanded={open}
      >
        <ChevronRight size={16} className="m-vm-group-chev" aria-hidden="true" />
        <span className="m-vm-group-title">{title}</span>
        {dirty ? <span className="m-vm-tag is-warn" data-dirty-badge="true">未保存</span> : null}
        {summary ? (
          <span
            className={`m-vm-group-summary${tone ? ` is-${tone}` : ""}`}
            data-group-summary="true"
          >
            {summary}
          </span>
        ) : null}
      </button>
      <div ref={bodyRef} className="m-vm-group-body" hidden={!open}>
        <VoiceSurfaceVisibleContext.Provider value={visible}>
          {(!lazy || everOpenedRef.current) && !(unmountOnClose && !open) && children}
        </VoiceSurfaceVisibleContext.Provider>
      </div>
    </section>
  );
}

/** 版本三保存栏：使用 `ui/Button`，零旧样式类名，保留 `data-dirty` 与状态播报。 */
export function ModelSaveBar({
  id,
  target,
  dirty,
  busy = false,
  saving = false,
  blocked = "",
  saveLabel = "",
  result,
  onSave,
  extra,
}) {
  const disabled = busy || saving || !dirty || Boolean(blocked);
  const reason = blocked || (!dirty ? "没有需要保存的修改" : "");
  return (
    <div className="m-vm-savebar" data-savebar="true" data-dirty={dirty ? "true" : "false"}>
      <Button
        variant="pri"
        size="sm"
        icon={<Save size={13} aria-hidden="true" />}
        busy={saving}
        onClick={onSave}
        disabled={disabled}
        id={id}
        title={reason || `保存${target}`}
      >
        {saving ? "保存中…" : saveLabel || `保存${target}`}
      </Button>
      {extra}
      {dirty && blocked ? <span className="m-vm-muted">{blocked}</span> : null}
      {result ? (
        <span className={result.ok ? "m-vm-ok" : "m-vm-bad"} role={result.ok ? "status" : "alert"}>
          {result.ok ? "✓ " : ""}
          {result.text}
          {result.action ? (
            <>
              {" "}
              <Button variant="ghost" size="sm" onClick={result.action.onClick} disabled={busy}>
                {result.action.label}
              </Button>
            </>
          ) : null}
        </span>
      ) : null}
    </div>
  );
}
