import { useEffect, useRef } from "react";
import { VOICE_GOTO_EVENT, voicePathFor } from "./voiceRoutes.js";

function resolveAnchor(anchor) {
  const direct = document.getElementById(anchor);
  if (direct) return direct;
  if (anchor === "voice-builtin-mix-select-vision") return document.querySelector("[data-mix-node=vision]");
  if (anchor === "voice-local-group-speaker") {
    return (
      document.querySelector('#voice-group-local-models [data-model-kind="speaker"]')
      || document.getElementById("voice-local-avail-fold")
      || document.getElementById("voice-local-models")
    );
  }
  return null;
}

function focusDestination({ group, anchor }) {
  let opened = false;
  const find = () => {
    const panel = resolveAnchor(anchor)?.closest("[data-voice-group]")
      || (group ? document.getElementById(`voice-group-${group}`) : null);
    const header = panel?.querySelector("[aria-expanded]");
    if (header?.getAttribute("aria-expanded") === "false") {
      if (!opened) {
        opened = true;
        header.click();
      }
      return false;
    }
    const el = resolveAnchor(anchor);
    if (!el || el.closest("[hidden]")) return false;
    for (let node = el; node; node = node.parentElement) {
      if (node.tagName === "DETAILS") {
        if (!node.open) node.open = true;
        node.dispatchEvent(new CustomEvent("moss:details-reveal"));
      }
    }
    el.scrollIntoView({ block: "center" });
    el.focus({ preventScroll: true });
    return true;
  };
  if (find()) return;
  // 路由模块、下载列表与折叠的模型配置都可能迟于导航挂载或正在展开。
  const observer = new MutationObserver(() => { if (find()) observer.disconnect(); });
  observer.observe(document.body, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["hidden", "aria-expanded"],
  });
  const timer = setTimeout(() => observer.disconnect(), 5000);
  return () => {
    clearTimeout(timer);
    observer.disconnect();
  };
}

export function useVoiceNavigation(path, navigate) {
  const pending = useRef(null);
  const cleanup = useRef(null);
  useEffect(() => {
    cleanup.current?.();
    const next = pending.current;
    pending.current = null;
    if (next?.path === path && next.anchor) cleanup.current = focusDestination(next);
    else if (path.startsWith("/device/voice/")) {
      const key = path.split("/")[3];
      const group = { dl: "local-models", clone: "managed-clone", role: "experience", words: "experience" }[key];
      if (group) cleanup.current = focusDestination({ group, anchor: key === "words" ? "voice-experience-accuracy" : "voice-group-" + group });
    }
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
