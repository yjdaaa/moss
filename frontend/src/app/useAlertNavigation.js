import { useCallback, useRef } from "react";
import { dismissOnAction, visibleAlerts } from "../alertsState.js";
import { postJson } from "../api/client.js";
import { writeFoldOpen } from "../foldState.js";
import { useAlerts } from "../useAlerts.js";
import { requestVoiceGoto } from "../voiceFocus.js";

const VOICE_SLOT_GROUP_MAP = {
  voice_asr: "builtin-model-asr",
  voice_llm: "builtin-model-llm",
  voice_tts: "builtin-model-tts",
  voice_vision: "vision",
  voice_jev: "builtin-model-jev",
};

const EMPTY_LIST = Object.freeze([]);

function useStableList(list) {
  const ref = useRef({ value: EMPTY_LIST, sig: "" });
  if (!Array.isArray(list)) return list;
  if (list.length === 0) return EMPTY_LIST;
  const sig = JSON.stringify(list);
  if (sig !== ref.current.sig) {
    ref.current = { value: list, sig };
  }
  return ref.current.value;
}

/**
 * 全局醒目提示导航、AI 槽位跳转与提示栈接入（shell.md 3.6）。
 * 只展示与导航，按钮 / 系统通知只把用户带到现有界面，不替用户做任何决定。
 */
export function useAlertNavigation({
  currentPath,
  mainRef,
  voiceEnabled,
  voiceStatusRef,
  navigate,
  openApprovals,
  setShowSettingsModal,
  setDrawAiSlotJump,
  approvalOpen,
  approvalSig,
  activeJobs,
  manualAirOffAlerts,
  voiceStatus,
  lowDisk,
  postJsonFn = postJson,
} = {}) {
  const openApprovalsRef = useRef(openApprovals);
  openApprovalsRef.current = openApprovals;
  const navigateRef = useRef(navigate);
  navigateRef.current = navigate;
  const postJsonRef = useRef(postJsonFn);
  postJsonRef.current = postJsonFn;

  const go = useCallback((target) => {
    if (!target) return;
    if (target.kind === "ack-air-off" && Array.isArray(target.jobIds)) {
      void Promise.all(
        target.jobIds
          .filter((id) => typeof id === "string" && id.trim())
          .map((id) => postJsonRef.current("/api/jobs/acknowledge-stop", { job_id: id.trim(), confirmed: true })),
      );
      return;
    }
    if (target.kind === "approvals") {
      openApprovalsRef.current?.();
    } else if (target.kind === "path" && typeof target.path === "string") {
      navigateRef.current?.(target.path);
    } else if (target.kind === "voice") {
      requestVoiceGoto({ tab: target.tab, group: target.group, target: target.target });
      navigateRef.current?.("/device/voice");
    }
  }, []);

  const jumpToSlot = useCallback(
    (slotId) => {
      if (!slotId) return;
      setShowSettingsModal?.(false);
      if (slotId === "draw_image" || slotId === "draw_text") {
        setDrawAiSlotJump?.({ slotId, nonce: Date.now() });
        navigateRef.current?.("/draw");
        return;
      }
      if (slotId === "laser_feedback") {
        if (voiceEnabled) {
          const isOfficial = voiceStatusRef?.current?.mode === "official";
          requestVoiceGoto(
            isOfficial
              ? { tab: "service", group: "official-jev" }
              : { tab: "models", group: "builtin-model-jev" },
          );
          navigateRef.current?.("/device/voice");
        } else {
          writeFoldOpen("settings-jev", true);
          if (setShowSettingsModal) {
            setShowSettingsModal(true);
            requestAnimationFrame(() => {
              document.getElementById("settings-jev")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
            });
          } else {
            navigateRef.current?.("/settings/ai");
          }
        }
        return;
      }
      if (voiceEnabled) {
        const group = VOICE_SLOT_GROUP_MAP[slotId];
        if (group) {
          requestVoiceGoto({ tab: "models", group });
          navigateRef.current?.("/device/voice");
        }
      }
    },
    [voiceEnabled, voiceStatusRef, setShowSettingsModal, setDrawAiSlotJump],
  );

  const stableJobs = useStableList(activeJobs);
  const stableAirOff = useStableList(manualAirOffAlerts);

  const { stack: alertStack, dismiss: dismissAlert } = useAlerts({
    voiceEnabled,
    approvalSig,
    jobViews: stableJobs,
    manualAirOff: stableAirOff,
    systemVoice: voiceStatus,
    systemLowDisk: lowDisk,
    onNavigate: go,
  });

  // 审批卡已经打开时，“有请求等待批准”的提示就是多余的，先收起；关掉审批卡后若仍有待批准会重新显示
  const { shown: shownAlerts, more: moreAlerts } = visibleAlerts(alertStack, {
    hideKeys: approvalOpen ? ["approvals"] : [],
  });

  const onAction = useCallback(
    (item) => {
      const target = item?.target;
      const alreadyAtPath =
        target?.kind === "path" &&
        typeof target.path === "string" &&
        (currentPath === target.path || window.location.pathname === target.path);
      go(target);
      if (alreadyAtPath) {
        mainRef?.current?.scrollTo?.({ top: 0, behavior: "smooth" });
        window.scrollTo?.({ top: 0, behavior: "smooth" });
      }
      if (item?.key && dismissOnAction(item)) {
        dismissAlert(item.key);
      }
    },
    [currentPath, dismissAlert, go, mainRef],
  );

  return {
    go,
    onAction,
    jumpToSlot,
    shownAlerts,
    moreAlerts,
    dismissAlert,
  };
}
