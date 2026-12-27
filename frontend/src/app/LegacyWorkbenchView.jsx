import React, { useEffect, useRef } from "react";
import { HomePage } from "../pages/HomePage.jsx";
import { TOOL_BUTTON_LABELS, normalizeMakeTool } from "../features/home/makeBridge.js";

/**
 * 过渡期旧工作台桥接视图：
 * 接收 `openMake(tool, draft)` 传入的目标工具与草稿，在外包 `.m-legacy` 中挂载旧 `HomePage`，
 * 挂载后自动切到对应工具标签，并在需要时触发工作台内置最近任务回填（绝不自动发送）。
 */
export function LegacyWorkbenchView({
  tool = "text",
  draft = null,
  needsDomRecall = false,
  onNavigate,
  connectionStatus,
  setConnectionStatus,
  dryRunStatus,
  onOpenConnection,
  mcpStatus,
  voiceStatus,
  onOpenVoice,
  activeJobs,
}) {
  const hostRef = useRef(null);
  const targetTool = normalizeMakeTool(tool);
  const draftId = draft?.workflow_id || "";

  useEffect(() => {
    const root = hostRef.current;
    if (!root) return undefined;
    let cancelled = false;
    const timers = [];

    if (targetTool !== "text") {
      const wantLabel = TOOL_BUTTON_LABELS[targetTool];
      const buttons = root.querySelectorAll(".hud-tool-card");
      for (const btn of buttons) {
        if (btn.textContent?.includes(wantLabel)) {
          btn.click();
          break;
        }
      }
    }

    if (needsDomRecall && draftId) {
      const details = root.querySelector("#wb-recent-tasks");
      if (details && !details.open) {
        details.open = true;
        details.dispatchEvent(new Event("toggle"));
      }
      let attempts = 0;
      const tryRecall = () => {
        if (cancelled) return;
        attempts += 1;
        const select = root.querySelector("#wb-recent-select");
        const recallBtn = root.querySelector("#wb-recent-recall");
        if (select && recallBtn && !recallBtn.disabled) {
          const match = Array.from(select.options || []).find((opt) => opt.value === draftId);
          if (match) {
            const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")?.set;
            if (setter) setter.call(select, draftId);
            else select.value = draftId;
            select.dispatchEvent(new Event("change", { bubbles: true }));
            const clickTimer = window.setTimeout(() => {
              if (cancelled) return;
              root.querySelector("#wb-recent-recall")?.click();
              if (details) details.open = false;
            }, 30);
            timers.push(clickTimer);
            return;
          }
        }
        if (attempts < 12) {
          timers.push(window.setTimeout(tryRecall, 120));
        }
      };
      timers.push(window.setTimeout(tryRecall, 120));
    }

    return () => {
      cancelled = true;
      for (const id of timers) window.clearTimeout(id);
    };
  }, [targetTool, needsDomRecall, draftId]);

  return (
    <div ref={hostRef} className="m-legacy-body">
      <HomePage
        onNavigate={onNavigate}
        connectionStatus={connectionStatus}
        setConnectionStatus={setConnectionStatus}
        dryRunStatus={dryRunStatus}
        onOpenConnection={onOpenConnection}
        mcpStatus={mcpStatus}
        voiceStatus={voiceStatus}
        onOpenVoice={onOpenVoice}
        activeJobs={activeJobs}
      />
    </div>
  );
}
