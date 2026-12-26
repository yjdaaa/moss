import { useEffect, useLayoutEffect, useRef } from "react";
import { VOICE_GOTO_EVENT, voicePathFor } from "./voiceRoutes.js";

function focusDestination({ group, anchor }) {
  let opened = false;
  const find = () => {
    const panel = document.getElementById(`voice-group-${group}`);
    const header = panel?.querySelector("[aria-expanded]");
    if (!opened && header?.getAttribute("aria-expanded") === "false") {
      opened = true;
      header.click();
    }
    const el = document.getElementById(anchor);
    if (!el) return false;
    for (let node = el.parentElement; node; node = node.parentElement) {
      if (node.tagName === "DETAILS") node.open = true;
    }
    el.scrollIntoView({ block: "center" });
    el.focus({ preventScroll: true });
    return true;
  };
  if (find()) return;
  // 路由模块、下载列表与折叠的模型配置都可能迟于导航挂载。
  const observer = new MutationObserver(() => { if (find()) observer.disconnect(); });
  observer.observe(document.body, { childList: true, subtree: true });
  const timer = setTimeout(() => observer.disconnect(), 5000);
  return () => {
    clearTimeout(timer);
    observer.disconnect();
  };
}

export function useVoiceNavigation(path, navigate) {
  const pending = useRef(null);
  const cleanup = useRef(null);
  useLayoutEffect(() => {
    cleanup.current?.();
    const next = pending.current;
    pending.current = null;
    if (next?.path === path && next.anchor) cleanup.current = focusDestination(next);
    return () => cleanup.current?.();
  }, [path]);
  useEffect(() => {
    const go = ({ detail }) => {
      const next = { ...voicePathFor(detail), group: detail.group };
      cleanup.current?.();
      if (path === next.path) {
        if (next.anchor) cleanup.current = focusDestination(next);
      } else {
        pending.current = next;
        navigate(next.path);
      }
    };
    window.addEventListener(VOICE_GOTO_EVENT, go);
    return () => window.removeEventListener(VOICE_GOTO_EVENT, go);
  }, [navigate, path]);
}
