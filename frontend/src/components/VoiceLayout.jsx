import React, { createContext, useContext, useEffect, useId, useRef, useState } from "react";
import { ChevronDown, Save } from "lucide-react";
import { readFoldOpen, writeFoldOpen } from "../foldState.js";

// 语音中心的分组与保存栏（UI-3，技术书 §9.5.1 r15）：
// 每个分组折叠时只显示一行摘要，展开后填写；每组一个保存按钮，按钮写明保存对象；
// 没改动时不能点；有改动时分组标题与所在标签显示“未保存”；保存结果显示在按钮旁。
// 未访问过的标签首次进入时挂载，访问后切换标签只隐藏不卸载，保留已填写草稿。

/** 当前分组所在标签（由页面提供）、表面可见性与上报未保存改动的回调。 */
const VoiceTabContext = createContext("");
const VoiceSurfaceVisibleContext = createContext(true);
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

const FrozenTabSubtree = React.memo(
  function FrozenTabSubtree({ children }) {
    return children;
  },
  (prev, next) => !prev.active && !next.active && prev.freezeKey === next.freezeKey,
);

export function VoiceTabPanel({ tab, active, freezeKey = "", children }) {
  const mountedRef = useRef(Boolean(active));
  const panelRef = useRef(null);
  const parentVisible = useContext(VoiceSurfaceVisibleContext);
  const visible = Boolean(parentVisible && active);
  if (active) mountedRef.current = true;
  useEffect(() => {
    if (!visible) pauseDescendantAudio(panelRef.current);
  }, [visible]);
  return (
    <VoiceTabContext.Provider value={tab}>
      <VoiceSurfaceVisibleContext.Provider value={visible}>
        <div
          ref={panelRef}
          className="voice-tabpanel"
          role="tabpanel"
          id={`voice-panel-${tab}`}
          aria-labelledby={`voice-page-tab-${tab}`}
          hidden={!active}
        >
          <FrozenTabSubtree active={active} freezeKey={freezeKey}>
            {mountedRef.current ? children : null}
          </FrozenTabSubtree>
        </div>
      </VoiceSurfaceVisibleContext.Provider>
    </VoiceTabContext.Provider>
  );
}

/** 页面内跳转事件（n69）：别的标签里的“去设置”按钮用它切标签并展开目标分组；只是导航，不改任何设置。 */
export const VOICE_GOTO_EVENT = "moss:voice-goto";
export const VOICE_SET_GROUP_OPEN_EVENT = "moss:voice-set-group-open";

export function gotoVoiceGroup(tab, group, target = "") {
  globalThis.dispatchEvent?.(new CustomEvent(VOICE_GOTO_EVENT, { detail: { tab, group, target } }));
}

/** `persist: false` 只改当前展开状态、不写入本机折叠偏好（程序自动展开 / 收起用，不替用户记住）。 */
export function setVoiceGroupOpen(id, open, { persist = true } = {}) {
  globalThis.dispatchEvent?.(new CustomEvent(VOICE_SET_GROUP_OPEN_EVENT, { detail: { id, open: Boolean(open), persist } }));
}

function revealDetails(element) {
  for (let cur = element; cur; cur = cur.parentElement) {
    if (cur.tagName === "DETAILS" && !cur.open) cur.open = true;
  }
}

function scrollAndFocusTarget(element, shouldFocus) {
  if (!element) return;
  revealDetails(element);
  if (typeof element.scrollIntoView === "function") element.scrollIntoView({ behavior: "smooth", block: "center" });
  if (!shouldFocus) return;
  if (!element.disabled && typeof element.focus === "function") {
    element.focus({ preventScroll: true });
    return;
  }
  // 目标控件暂处于禁用态（如 lazy 分组首次挂载正扫描设备）时，先将焦点带入所属卡片容器
  const fallback = typeof element.closest === "function" ? element.closest("[tabindex]") : null;
  if (fallback && typeof fallback.focus === "function") {
    fallback.focus({ preventScroll: true });
  }
}

/** 展开分组（已展开则不动）并滚动到分组或其中某个元素；目标是表单控件时顺便聚焦。 */
export function focusVoiceGroup(group, target = "") {
  if (group) {
    const header = document.querySelector(`#voice-group-${group} > .voice-group-h`);
    if (header && header.getAttribute("aria-expanded") !== "true") header.click();
  }
  const targetEl = target ? document.getElementById(target) : null;
  if (targetEl) {
    scrollAndFocusTarget(targetEl, true);
    return;
  }
  const groupEl = group ? document.getElementById(`voice-group-${group}`) : null;
  scrollAndFocusTarget(groupEl, false);
  // lazy 分组首次展开时子元素在下次提交后挂载，下一帧补一次精确滚动与聚焦
  if (target && typeof globalThis.requestAnimationFrame === "function") {
    globalThis.requestAnimationFrame(() => {
      scrollAndFocusTarget(document.getElementById(target), true);
    });
  }
}

/** 向页面上报“本分组有未保存改动”；卸载时自动清除。 */
export function useVoiceDirty(dirty) {
  const report = useContext(VoiceDirtyContext);
  const tab = useContext(VoiceTabContext);
  const id = useId();
  useEffect(() => {
    report(id, dirty ? tab || "?" : "");
  }, [report, id, tab, dirty]);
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
  return (
    <section className={`voice-group${open ? " open" : ""}`} id={`voice-group-${id}`} aria-label={label || title}>
      <button type="button" className="voice-group-h" onClick={toggle} aria-expanded={open}>
        <ChevronDown size={15} className="voice-group-chevron" aria-hidden="true" />
        <span className="voice-group-title">{title}</span>
        {dirty && <span className="ob-pill ob-pill--warn voice-dirty">未保存</span>}
        {summary ? <span className={`voice-group-summary${tone ? ` voice-${tone}` : ""}`}>{summary}</span> : null}
        {!open && actionLabel ? <span className="voice-group-action" aria-hidden="true">{actionLabel}</span> : null}
      </button>
      <div ref={bodyRef} className="voice-group-body" hidden={!open}>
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
    <div className="voice-savebar" data-dirty={dirty ? "true" : "false"}>
      {primaryOverride || (
        <button type="button" className="btn btn-primary" onClick={onSave} disabled={disabled} id={id} title={reason || `保存${target}`}>
          <Save size={13} /> {saving ? "保存中…" : saveLabel || `保存${target}`}
        </button>
      )}
      {extra}
      {!primaryOverride && dirty && blocked ? <span className="voice-muted">{blocked}</span> : null}
      {result ? (
        <span className={result.ok ? "voice-ok" : "voice-bad"} role={result.ok ? "status" : "alert"}>
          {result.ok ? "✓ " : ""}
          {result.text}
          {result.action ? (
            <button type="button" className="btn btn-ghost voice-inline-btn" onClick={result.action.onClick} disabled={busy}>
              {result.action.label}
            </button>
          ) : null}
        </span>
      ) : null}
    </div>
  );
}
