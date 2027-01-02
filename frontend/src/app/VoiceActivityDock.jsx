import { useVoiceBuiltin } from "../features/voice/VoiceRuntimeProvider.jsx";
import { Button, Dot, IconButton, ProgressBar } from "../ui/index.js";
import "../features/run/notices.css";
import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronDown, Eye, Mic, ShieldAlert } from "lucide-react";
import { createPollRunner } from "../shared/lib/pollGuard.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../shared/voice/voiceApi.js";
import {
  VOICE_DOCK_POLL_MS,
  VOICE_DOCK_TOOL_LINGER_MS,
  activeLaserTool,
  activeVoiceDeviceTitle,
  nextRecentTool,
  readVoiceDockCollapsed,
  shouldPollVoiceSessions,
  voiceDockView,
  writeVoiceDockCollapsed,
} from "../features/voice/voiceDockState.js";

/**
 * 全局“小智 · 雕刻同步”悬浮小窗（2026-11-16 用户要求）：挂在 App 级，任何页面都能看到小智此刻在听 / 想 / 说、
 * 刚调用了哪个雕刻工具、当前雕刻进度，以及有待确认预览或待批准请求时的入口。
 * 只读展示：不显示对话原文，不发任何写请求；确认、开刻、审批仍只在 AiPreviewCenter / ApprovalCenter 里完成。
 */
export function VoiceActivityDock({
  voiceEnabled = false,
  voiceStatus = null,
  jobs = [],
  run,
  previewWaiting = 0,
  onOpenPreview = null,
  approvalWaiting = 0,
  onOpenApprovals = null,
} = {}) {
  const runtimePolling = useVoiceBuiltin((state) => state.polling);
  const [collapsed, setCollapsed] = useState(readVoiceDockCollapsed);
  const [currentTool, setCurrentTool] = useState("");
  const [activeDeviceTitle, setActiveDeviceTitle] = useState("");
  const [recentTool, setRecentTool] = useState(null);
  const [, setClock] = useState(0);
  const polling = shouldPollVoiceSessions({ voiceEnabled, voiceStatus });
  const pollingRef = useRef(polling);
  pollingRef.current = polling;

  const applyBuiltinSnap = useCallback((status) => {
    if (!status || typeof status !== "object") return;
    const label = activeLaserTool(status);
    setCurrentTool(label);
    setActiveDeviceTitle(activeVoiceDeviceTitle(status));
    if (label) setRecentTool((prev) => nextRecentTool(prev, label, Date.now()));
  }, []);

  // 订阅全局内置语音状态事件：在共享轮询或配网弹窗已拉取状态时直接复用，不重复发起 Tauri IPC
  useEffect(() => {
    if (!polling || typeof window === "undefined") return undefined;
    const onStatus = (event) => {
      if (pollingRef.current && event?.detail?.status) {
        applyBuiltinSnap(event.detail.status);
      }
    };
    window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
    return () => window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
  }, [polling, applyBuiltinSnap]);

  // 小智非空闲且共享轮询暂停时读内置语音会话，空闲时不再轮询
  useEffect(() => {
    if (!polling) {
      setCurrentTool("");
      setActiveDeviceTitle("");
      return undefined;
    }
    if (runtimePolling) {
      return undefined;
    }
    let cancelled = false;
    const sync = createPollRunner(async (isCurrent) => {
      let status = null;
      try {
        status = await voiceApi.builtinStatusLiteShared();
      } catch {
        return;
      }
      if (cancelled || !isCurrent() || !pollingRef.current) return;
      applyBuiltinSnap(status);
    });
    void sync();
    const timer = setInterval(() => {
      if (!document.hidden) void sync();
    }, VOICE_DOCK_POLL_MS);
    return () => {
      cancelled = true;
      sync.invalidate();
      clearInterval(timer);
    };
  }, [polling, runtimePolling, applyBuiltinSnap]);

  // “刚才调用”到期后重绘一次即可消失
  useEffect(() => {
    if (!recentTool || polling) return undefined;
    const left = recentTool.at + VOICE_DOCK_TOOL_LINGER_MS - Date.now();
    if (left <= 0) return undefined;
    const timer = setTimeout(() => setClock((n) => n + 1), left + 50);
    return () => clearTimeout(timer);
  }, [recentTool, polling]);

  const toggle = useCallback(() => {
    setCollapsed((value) => {
      writeVoiceDockCollapsed(!value);
      return !value;
    });
  }, []);

  const dockRef = useRef(null);
  const view = voiceDockView({
    voiceEnabled,
    voiceStatus,
    currentTool,
    activeDeviceTitle,
    recentTool,
    jobs,
    previewWaiting,
    approvalWaiting,
    now: Date.now(),
  });

  // 实时把可见小智浮条相对主内容区底边占据的高度写进 --m-voice-dock-safe-bottom，
  // 让全站页面滚到底时主按钮与吸底操作条都能完整露在浮条上方、点得到（G-01）。
  useLayoutEffect(() => {
    if (typeof document === "undefined") return undefined;
    const root = document.documentElement;
    if (!view.visible) {
      root.style.setProperty("--m-voice-dock-safe-bottom", "0px");
      return undefined;
    }
    const el = dockRef.current;
    if (!el) return undefined;
    let rafId = 0;
    const sync = () => {
      rafId = 0;
      const rect = el.getBoundingClientRect();
      if (!(rect.width > 0 && rect.height > 0)) {
        root.style.setProperty("--m-voice-dock-safe-bottom", "0px");
        return;
      }
      const mainRect = document.querySelector(".m-main")?.getBoundingClientRect?.();
      const bottomEdge = mainRect && mainRect.height > 0 ? mainRect.bottom : window.innerHeight;
      const overlap = Math.max(0, bottomEdge - rect.top);
      const safePx = overlap > 0 ? Math.ceil(overlap + 16) : 0;
      root.style.setProperty("--m-voice-dock-safe-bottom", `${safePx}px`);
    };
    const schedule = () => {
      if (rafId) return;
      if (typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
        rafId = window.requestAnimationFrame(sync);
      } else {
        sync();
      }
    };
    sync();
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
    observer?.observe(el);
    window.addEventListener("resize", schedule);
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      observer?.disconnect();
      window.removeEventListener("resize", schedule);
      root.style.setProperty("--m-voice-dock-safe-bottom", "0px");
    };
  }, [view.visible, collapsed, view.tool?.text, view.job?.text, view.previewText, view.approvalText]);

  if (!view.visible) return null;
  const phase = view.voice?.phase || "none";

  if (collapsed) {
    return (
      <aside ref={dockRef} className="m-activity" id="voice-dock-pill" data-phase={phase} data-attention={view.attention}>
        <Button id="voice-dock-pill-open" variant="ghost" onClick={toggle} title="展开小智雕刻同步" icon={<Mic />}>
          <span id="voice-dock-pill-text">{run?.stale && view.job ? "小智 · 任务状态未知" : view.pillText}</span>
        </Button>
      </aside>
    );
  }
  return (
    <section ref={dockRef} className="m-activity" id="voice-dock" aria-label="小智雕刻同步" data-phase={phase}>
      <div className="m-activity-head">
        <Mic size={18} aria-hidden="true" /><b>小智</b>
        {view.voice && <span id="voice-dock-voice">
          <Dot tone="ok" /><span id="voice-dock-phase">{view.voice.phaseText}</span> {view.voice.devicesText}
        </span>}
        <IconButton shape="square" size="sm" id="voice-dock-collapse" onClick={toggle} label="收起小智活动"><ChevronDown /></IconButton>
      </div>
      {view.tool && <div id="voice-dock-tool" data-active={view.tool.active}>{view.tool.text}</div>}
      {view.job && (
        <Button id="voice-dock-job" onClick={run?.open} title="打开任务面板">
          <span id="voice-dock-job-text">{run?.stale ? "任务状态未知" : view.job.text}</span>
          {!run?.stale && view.job.percent !== null && <ProgressBar value={view.job.percent} />}
        </Button>
      )}
      {view.previewText && (
        <Button icon={<Eye />} id="voice-dock-preview" onClick={() => typeof onOpenPreview === "function" && onOpenPreview()}>
          {view.previewText} · 查看
        </Button>
      )}
      {view.approvalText && (
        <Button icon={<ShieldAlert />} id="voice-dock-approval" onClick={() => typeof onOpenApprovals === "function" && onOpenApprovals()}>
          {view.approvalText} · 查看
        </Button>
      )}
    </section>
  );
}
