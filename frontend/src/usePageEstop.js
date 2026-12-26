import { useCallback, useEffect, useRef } from "react";
import { postJson } from "./api/client.js";
import { clearEstopPending, showEstopResult } from "./appDialog.js";
import { announceEstopPressed, beginEstopRun, currentEstopRun, onEmergencyStop, onEstopPressed } from "./estopBus.js";
import {
  createPageEstopResponder,
  ESTOP_SEND_TIMEOUT_MS,
  mergePageEstopOutcomes,
  sendEstopOnce,
  stopPageTarget,
} from "./globalEstop.js";
import { pendingStartupEstop } from "./startupEstop.js";

/** 急停写出请求：只走 `/api/safe-action`，带短时限，挂起时也能尽快轮到下一条通道（2026-11-05）。 */
export function sendEstopRequest(path, body) {
  return postJson(path, body, { timeoutMs: ESTOP_SEND_TIMEOUT_MS });
}

/** 急停发出后这么久还没有结果，就先提示用实体急停，不让人干等到请求超时。 */
const ESTOP_NOTICE_DELAY_MS = 500;

let unanswered = 0;
let noticeTimer = null;

/** 跑完一次急停（可能依次试几条通道）；迟迟没有结果先提示，全部跑完就撤掉提示。 */
export async function trackEstop(flow) {
  unanswered += 1;
  if (unanswered === 1) {
    noticeTimer = setTimeout(() => {
      void showEstopResult("急停请求还没有收到回音，不能确认机器已停。如设备仍在运动或出光，请立即使用实体急停。", {
        run: currentEstopRun(),
        pending: true,
        title: "急停未确认",
        tone: "error",
      });
    }, ESTOP_NOTICE_DELAY_MS);
  }
  try {
    return await flow();
  } finally {
    unanswered -= 1;
    if (unanswered === 0) {
      clearTimeout(noticeTimer);
      clearEstopPending();
    }
  }
}

/** 再次按下急停时，上一次还没跑完：明说还不能确认已停。 */
export function warnIfEstopUnanswered() {
  if (unanswered === 0) return;
  void showEstopResult("上一次急停请求还没有返回，不能确认机器已停。如设备仍在运动或出光，请立即使用实体急停。", {
    run: currentEstopRun(),
    pending: true,
    title: "急停未确认",
    tone: "error",
  });
}

/** 急停按下时放弃本弹窗里还没发出去的操作；`handler` 只收起界面，不发任何请求。 */
export function useEstopAbandon(handler) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => onEstopPressed(() => latest.current?.()), []);
}

/**
 * 页面急停（工作台 / 画板 / 数字孪生共用，2026-11-05）：
 * - `getContext({ connectedTarget })` 返回 `{ jobId, target }`（`target` 为 `estopTargetArgs` 形状或 null），或这样的数组
 *   （正在刻的设备，再用 `withConnectedEstopTarget` 补上按下那一刻连着的设备）：按钮并行向每个目标发急停，结果合并后报告一次。
 *   顶栏触发时 `connectedTarget` 是按下时的快照，必须照用；页面按钮触发时为 undefined，页面现读即可；
 * - `report(outcome, run, contexts)` 展示 `stopPageTarget` 的结果，`run` 原样交给 `showEstopResult`，
 *   `contexts` 经 `estopResultTargets` 标明是哪几台；
 * - 返回的函数供页面急停按钮直接调用；同时注册顶栏急停事件，按同一机制补发 0x18。
 * 不加确认框：急停路径不得多一步。
 */
export function usePageEmergencyStop(getContext, report) {
  const latest = useRef({ getContext, report });
  latest.current = { getContext, report };

  const run = useCallback(async (context) => {
    const estopRun = currentEstopRun();
    const outcome = await trackEstop(() => stopPageTarget(sendEstopRequest, context || {}));
    await latest.current.report?.(outcome, estopRun, context ? [context] : []);
    return outcome;
  }, []);

  useEffect(
    () => onEmergencyStop(createPageEstopResponder((press) => latest.current.getContext?.(press), run), globalThis.window, { byTarget: true }),
    [run],
  );

  // 按钮 onClick 会传入事件对象，这里忽略参数、每次读取最新的页面目标
  return useCallback(async () => {
    announceEstopPressed();
    warnIfEstopUnanswered();
    const estopRun = beginEstopRun();
    const contexts = [latest.current.getContext?.({}) || {}]
      .flat()
      .filter((context) => context && ((typeof context.jobId === "string" && context.jobId.trim()) || context.target));
    if (contexts.length === 0) {
      // 刚打开、还没连上过：带上启动要连的那台地址发，补发与结果提示都由它负责
      const startup = pendingStartupEstop();
      if (startup) return startup.press({ sendStop: sendEstopRequest, run: estopRun, track: trackEstop }).done;
      // 没连着、也没有正在刻的：不猜设备，但仍告诉后端按过急停，等着启动的请求才会作废
      const late = await trackEstop(() => sendEstopOnce(sendEstopRequest));
      const outcome = late.kind === "sent" ? late : { ...late, kind: "no_target" };
      await latest.current.report?.(outcome, estopRun, []);
      return outcome;
    }
    if (contexts.length === 1) return run(contexts[0]);
    const paired = await trackEstop(() =>
      Promise.all(contexts.map(async (context) => ({ context, outcome: await stopPageTarget(sendEstopRequest, context) }))),
    );
    const outcome = mergePageEstopOutcomes(paired.map((item) => item.outcome));
    const failedContexts = paired.filter((item) => item.outcome?.kind !== "sent").map((item) => item.context);
    await latest.current.report?.(outcome, estopRun, failedContexts.length > 0 ? failedContexts : contexts);
    return outcome;
  }, [run]);
}
