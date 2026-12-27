import { useCallback, useEffect, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import { createNotifier } from "./alertNotifier.js";
import { readVoiceSignals, subscribeAlertSignals } from "./alertSignals.js";
import {
  TARGETS,
  alertJobsFromViews,
  applyEvents,
  armFadeTimers,
  approvalIdsFromSig,
  builtinStatusNextDelay,
  classifyWorkflowOutcome,
  createAlertPollLoop,
  detectAlerts,
  dismissAlert,
  emptyBuiltinStatusPoll,
  emptyMemory,
  emptyStack,
  expireAlerts,
  isTargetGroupVisibleInFront,
  isUsableBuiltinStatus,
  nextExpiry,
  pauseFadeTimers,
  pendingJobLookups,
  planNotifications,
  readDesktopNotify,
  recordBuiltinStatusAttempt,
  recordBuiltinStatusOutcome,
  shouldFetchBuiltinStatus,
  shouldPollWhileHidden,
  syncBuiltinStatusLifecycle,
  voiceRunFromSystemInfo,
  windowInFront,
} from "./alertsState.js";
import { jobsView, manualAirOffAlertsView } from "../../jobProgressState.js";
import { DRAW_LAST_PREVIEW_KEY } from "../../drawScenePersist.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../../voiceApi.js";

// 全局醒目提示的数据汇集（融合技术书 r89）。只读：不发任何写请求，也不替用户做任何决定。
//
// 数据尽量复用已有轮询，不另起高频请求：
// - 窗口可见时：待批准数、任务进度、语音服务是否在运行都来自 App 已有的轮询（系统信息每 3 秒、任务浮层、
//   内置语音状态广播事件）；这里只在“有事要盯”时才补请求——已消失任务的最终状态、模型下载 / 环境准备进度、推送结果。
// - 窗口被遮住或最小化（document.hidden）时，已有轮询都会暂停，系统通知却正是为这种时候准备的，
//   所以由这里按慢节奏补一轮（空闲 20 秒、有事 8 秒）；但「桌面通知」关着、或发送方是 noop（Android、没有
//   Notification 的浏览器）时补了也发不出通知，这一轮就跳过。
// - 什么都不用盯且窗口可见时，这里完全不发请求。

const HIDDEN_IDLE_MS = 20_000;
const HIDDEN_BUSY_MS = 8_000;
const LOOKUP_MS = 1_500;
const PREP_MS = 3_000;
const PUSH_WAKE_MS = 10_000;
const PUSH_FIRMWARE_MS = 30_000;
const VOICE_CAMERA_BLUR_MS = 6_000;
const STATUS_FRESH_MS = 2_500;
const WATCH_MS = { models: 3 * 60_000, firmware: 2 * 60_000, wake: 2 * 60_000 };

function readDrawPreviewWorkflowId() {
  try {
    const raw = globalThis.localStorage?.getItem(DRAW_LAST_PREVIEW_KEY);
    const parsed = raw ? JSON.parse(raw) : null;
    return typeof parsed?.workflowId === "string" ? parsed.workflowId.trim() : "";
  } catch {
    return "";
  }
}

/** 窗口不可见时是否还要为系统通知补一轮请求（「桌面通知」开着，且发送方真能发）。 */
function hiddenPollingOn(notifier) {
  return shouldPollWhileHidden({ hidden: document.hidden, notifyEnabled: readDesktopNotify(), notifierKind: notifier?.kind });
}

async function lookupWorkflowOutcome(workflowId) {
  let isCalibration = false;
  let res = await postJson("/api/workflow", { action: "status", workflow_id: workflowId }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
  if (!(res?.ok && res?.data?.success)) {
    // 材料标定矩阵的任务编号不是 workflow
    isCalibration = true;
    res = await postJson("/api/material-lab/status", { calibration_id: workflowId }, { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
  }
  if (!(res?.ok && res?.data?.success)) return { workflowId, outcome: "missing" };
  const result = res.data.result;
  const target = isCalibration
    ? TARGETS.materialLab
    : result?.draw_lab || result?.source_type === "draw"
      ? TARGETS.draw
      : TARGETS.workbench;
  return { workflowId, target, ...classifyWorkflowOutcome(result) };
}

/**
 * @param {object} props
 * @param {boolean} props.voiceEnabled 桌面端语音中心可用（决定是否关心语音相关提示）
 * @param {string|null} props.approvalSig `/api/system/info` 的 `pending_approval_sig`
 * @param {object[]} props.jobViews 任务浮层回传的任务视图
 * @param {object|null} props.systemVoice `/api/system/info` 的 `voice`
 * @param {(target: object) => void} props.onNavigate 点击系统通知后回到哪（只是导航）
 */
export function useAlerts({
  voiceEnabled = false,
  approvalSig = null,
  jobViews = [],
  manualAirOff = null,
  systemVoice = null,
  systemLowDisk = null,
  onNavigate = null,
}) {
  const [stack, setStack] = useState(emptyStack);
  const memoryRef = useRef(emptyMemory());
  const notifierRef = useRef(null);
  if (!notifierRef.current) notifierRef.current = createNotifier();
  const latestRef = useRef({ voiceRun: null });
  const builtinLowDiskAtRef = useRef(0);
  const isBuiltinLowDiskFresh = () =>
    latestRef.current.voiceRun?.mode === "builtin"
    && builtinLowDiskAtRef.current > 0
    && Date.now() - builtinLowDiskAtRef.current < 30_000;
  const statusPollRef = useRef(emptyBuiltinStatusPoll());
  const watchRef = useRef({ models: 0, firmware: 0, wake: 0 });
  const voiceEnabledRef = useRef(voiceEnabled);
  voiceEnabledRef.current = voiceEnabled;
  const navigateRef = useRef(onNavigate);
  navigateRef.current = onNavigate;
  const aliveRef = useRef(true);
  const wakeLoopRef = useRef(() => {});
  const rescheduleLoopRef = useRef(() => {});
  const visibleRef = useRef(typeof document === "undefined" ? true : !document.hidden);

  const process = useCallback((partial) => {
    const now = Date.now();
    const snapshot = { ...partial };
    if (partial.voiceRun) {
      const signals = readVoiceSignals();
      snapshot.voiceSignals = signals;
      syncBuiltinStatusLifecycle(statusPollRef.current, signals.lifecycleAt);
    }
    const { memory, events } = detectAlerts(memoryRef.current, snapshot, now);
    memoryRef.current = memory;
    if (events.length > 0) {
      const stackEvents = events.map((event) =>
        event?.type === "raise" &&
        event.alert?.category === "prep-failed" &&
        isTargetGroupVisibleInFront(event.alert.target)
          ? { type: "resolve", key: event.alert.key }
          : event,
      );
      setStack((previous) => applyEvents(previous, stackEvents, now, { visible: !document.hidden }));
      for (const item of planNotifications(events, { enabled: readDesktopNotify(), focused: windowInFront() })) {
        const kindBefore = notifierRef.current.kind;
        void notifierRef.current.notify(item).then(() => {
          if (aliveRef.current && notifierRef.current.kind !== kindBefore) rescheduleLoopRef.current();
        });
      }
    }
    wakeLoopRef.current();
  }, []);

  // ---- 后台盯守循环：只在有事要盯（或窗口被遮住）时运行，空闲即停 ----
  useEffect(() => {
    aliveRef.current = true;
    const watching = (name) => watchRef.current[name] > Date.now();

    const fetchBuiltinStatus = async (forceFresh = false) => {
      const poll = statusPollRef.current;
      const now = Date.now();
      syncBuiltinStatusLifecycle(poll, readVoiceSignals().lifecycleAt);
      if (!shouldFetchBuiltinStatus(poll, now, forceFresh ? 0 : STATUS_FRESH_MS)) return;
      recordBuiltinStatusAttempt(poll, now);
      try {
        const res = await voiceApi.builtinStatusLiteShared();
        recordBuiltinStatusOutcome(poll, isUsableBuiltinStatus(res), Date.now());
      } catch {
        recordBuiltinStatusOutcome(poll, false, Date.now());
      }
    };

    const needs = () => {
      const memory = memoryRef.current;
      const voiceOn = voiceEnabledRef.current;
      const voiceCameraWatch =
        voiceOn &&
        latestRef.current.voiceRun?.mode === "builtin" &&
        latestRef.current.voiceRun?.running === true &&
        readDesktopNotify() &&
        notifierRef.current?.kind !== "noop" &&
        !windowInFront();
      return {
        lookups: pendingJobLookups(memory).length > 0,
        status:
          voiceOn &&
          (memory.voice.needStatus ||
            Object.keys(memory.models.busy).length > 0 ||
            memory.models.laya === "running" ||
            watching("models")),
        voiceCameraWatch,
        wakePush: voiceOn && (Object.keys(memory.push.wake).length > 0 || watching("wake")),
        firmwarePush: voiceOn && (Object.keys(memory.push.firmware).length > 0 || watching("firmware")),
      };
    };

    const hiddenCollect = async () => {
      const res = await getJson("/api/system/info", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
      if (!aliveRef.current || !(res?.ok && res?.data?.success)) return;
      const info = res.data.result || {};
      const partial = { approvalIds: approvalIdsFromSig(info.pending_approval_sig) };
      if (voiceEnabledRef.current && !isBuiltinLowDiskFresh() && typeof info.process_trace_low_disk === "boolean") {
        partial.lowDisk = info.process_trace_low_disk;
      }
      const run = voiceEnabledRef.current ? voiceRunFromSystemInfo(info.voice) : null;
      if (run) {
        latestRef.current.voiceRun = run;
        partial.voiceRun = run;
      }
      process(partial);
      const memory = memoryRef.current;
      if (info.active_job_count !== 0 || Object.keys(memory.jobs.seen).length > 0) {
        const jobs = await getJson("/api/jobs/stop-targets", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
        if (aliveRef.current && jobs?.ok && jobs?.data?.success && Array.isArray(jobs.data.result?.jobs)) {
          process({
            jobs: alertJobsFromViews(jobsView(jobs.data.result), { drawWorkflowId: readDrawPreviewWorkflowId() }),
            manualAirOff: manualAirOffAlertsView(jobs.data.result),
          });
        }
      }
      if (run?.mode === "builtin") {
        // 经 VOICE_BUILTIN_STATUS_EVENT 回到下面的监听；失败时同样按退避重试
        await fetchBuiltinStatus(true);
      }
    };

    const tick = async () => {
      const want = needs();
      if (want.lookups) {
        const outcomes = await Promise.all(pendingJobLookups(memoryRef.current).map((id) => lookupWorkflowOutcome(id).catch(() => ({ workflowId: id, outcome: "missing" }))));
        if (aliveRef.current) process({ outcomes });
      }
      if (document.hidden) {
        if (hiddenPollingOn(notifierRef.current)) await hiddenCollect();
      } else if (want.status || want.voiceCameraWatch) {
        await fetchBuiltinStatus(false);
      }
      const push = {};
      if (want.firmwarePush) {
        const firmware = await voiceApi.firmwareStatus().catch(() => null);
        if (firmware && Array.isArray(firmware.records)) {
          push.firmware = firmware.records;
          push.nowSec = Number(firmware.now) || Date.now() / 1000;
        }
      }
      if (want.wakePush) {
        const wake = await voiceApi.wakewordStatus().catch(() => null);
        if (wake && Array.isArray(wake.devices)) push.wake = wake.devices;
      }
      if (aliveRef.current && (push.firmware !== undefined || push.wake !== undefined)) {
        process({ ...push, nowSec: push.nowSec ?? Date.now() / 1000 });
      }
    };

    const nextDelay = () => {
      const now = Date.now();
      const want = needs();
      const memory = memoryRef.current;
      const jobsRunning = Object.keys(memory.jobs.seen).length > 0;
      const statusBackingOff = statusPollRef.current.retryAt > now;
      const busy = want.lookups || (want.status && !statusBackingOff) || want.wakePush || jobsRunning || memory.approvals.notified > 0;
      if (hiddenPollingOn(notifierRef.current)) return busy || want.firmwarePush ? HIDDEN_BUSY_MS : HIDDEN_IDLE_MS;
      const delays = [];
      if (want.lookups) delays.push(LOOKUP_MS);
      if (want.status) delays.push(builtinStatusNextDelay(statusPollRef.current, now, PREP_MS));
      else if (want.voiceCameraWatch) delays.push(builtinStatusNextDelay(statusPollRef.current, now, VOICE_CAMERA_BLUR_MS));
      if (want.wakePush) delays.push(PUSH_WAKE_MS);
      if (want.firmwarePush) delays.push(PUSH_FIRMWARE_MS);
      return delays.length > 0 ? Math.min(...delays) : null;
    };

    const pollLoop = createAlertPollLoop({ tick, nextDelay });
    wakeLoopRef.current = () => pollLoop.wake();
    rescheduleLoopRef.current = () => pollLoop.rescheduleNow();

    const onVisibility = () => pollLoop.rescheduleNow();
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("blur", onVisibility);
    window.addEventListener("focus", onVisibility);
    if (hiddenPollingOn(notifierRef.current)) pollLoop.wake();

    return () => {
      aliveRef.current = false;
      wakeLoopRef.current = () => {};
      rescheduleLoopRef.current = () => {};
      pollLoop.stop();
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("blur", onVisibility);
      window.removeEventListener("focus", onVisibility);
    };
  }, [process]);

  // ---- 内置语音状态广播（语音中心、设备允许弹窗、小窗已在拉取，这里零额外请求） ----
  useEffect(() => {
    if (!voiceEnabled) return undefined;
    const onStatus = (event) => {
      const status = event?.detail?.status;
      if (!isUsableBuiltinStatus(status)) return;
      if (typeof status.process_trace_low_disk === "boolean") {
        builtinLowDiskAtRef.current = Date.now();
      }
      recordBuiltinStatusOutcome(statusPollRef.current, true, Date.now());
      // 带上最近一次的运行状态：自动启动失败的原因（last_error）只在这份状态里
      process({ builtin: status, voiceRun: latestRef.current.voiceRun || undefined });
    };
    window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
    return () => window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
  }, [voiceEnabled, process]);

  // ---- 只有前端知道的信号：用户停止服务、后台准备开始 / 结束、推送 ----
  useEffect(
    () =>
      subscribeAlertSignals((event) => {
        if (event.type === "watch" && WATCH_MS[event.what]) {
          watchRef.current[event.what] = Date.now() + WATCH_MS[event.what];
          wakeLoopRef.current();
        } else if (event.type === "clone") {
          process({ cloneEvents: [event] });
        } else if (event.type === "push" && event.kind === "wake") {
          process({ wakePushed: [event.deviceId] });
          rescheduleLoopRef.current();
        } else if (event.type === "push" && event.kind === "firmware-offer") {
          process({ firmwareOffered: [event.deviceId] });
          rescheduleLoopRef.current();
        } else if (event.type === "push" && event.kind === "firmware-cancel") {
          process({ firmwareCancelled: [event.deliveryId] });
        } else if (event.type === "push" && event.kind === "firmware-uncancel") {
          process({ firmwareUncancelled: [event.deliveryId] });
        } else if (event.type === "voice" && latestRef.current.voiceRun) {
          process({ voiceRun: latestRef.current.voiceRun });
        }
      }),
    [process],
  );

  // ---- 已有轮询的结果 ----
  useEffect(() => {
    process({ approvalIds: approvalIdsFromSig(approvalSig) });
  }, [approvalSig, process]);

  useEffect(() => {
    process({ jobs: alertJobsFromViews(jobViews, { drawWorkflowId: readDrawPreviewWorkflowId() }) });
  }, [jobViews, process]);

  useEffect(() => {
    if (Array.isArray(manualAirOff)) {
      process({ manualAirOff });
    }
  }, [manualAirOff, process]);

  useEffect(() => {
    if (!voiceEnabled) return;
    const run = voiceRunFromSystemInfo(systemVoice);
    if (!run) return;
    latestRef.current.voiceRun = run;
    process({ voiceRun: run });
  }, [voiceEnabled, systemVoice, process]);

  useEffect(() => {
    if (!voiceEnabled || isBuiltinLowDiskFresh() || typeof systemLowDisk !== "boolean") return;
    process({ lowDisk: systemLowDisk });
  }, [voiceEnabled, systemLowDisk, process]);

  // 服务不在运行时要等一小段时间才算“意外”，时间到了即使状态没变也要重判（纯本地计算，不发请求）
  useEffect(() => {
    const timer = setInterval(() => {
      if (memoryRef.current.voice.stoppedSince !== null && latestRef.current.voiceRun) {
        process({ voiceRun: latestRef.current.voiceRun });
      }
    }, 3000);
    return () => clearInterval(timer);
  }, [process]);

  // ---- 点系统通知后的导航 ----
  useEffect(
    () =>
      notifierRef.current.onClick((target) => {
        if (target) navigateRef.current?.(target);
      }),
    [],
  );

  // ---- 完成类提示淡出：只在窗口可见时计时，用户回来后才走完整的停留时间 ----
  useEffect(() => {
    const onVisible = () => {
      const visible = !document.hidden;
      if (visible === visibleRef.current) return;
      visibleRef.current = visible;
      setStack((previous) => (visible ? armFadeTimers(previous, Date.now()) : pauseFadeTimers(previous, Date.now())));
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, []);

  useEffect(() => {
    if (document.hidden) return undefined;
    const at = nextExpiry(stack);
    if (at === null) return undefined;
    const timer = setTimeout(() => setStack((previous) => expireAlerts(previous, Date.now())), Math.max(0, at - Date.now()) + 20);
    return () => clearTimeout(timer);
  }, [stack]);

  const dismiss = useCallback((key) => setStack((previous) => dismissAlert(previous, key)), []);

  return { stack, dismiss };
}
