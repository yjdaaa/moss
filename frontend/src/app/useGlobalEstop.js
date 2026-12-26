import { useCallback, useRef } from "react";
import { getJson } from "../api/client.js";
import { showEstopResult } from "../appDialog.js";
import { announceEstopPressed, beginEstopRun, requestEmergencyStop } from "../estopBus.js";
import {
  ESTOP_LOOKUP_TIMEOUT_MS,
  connectedEstopTarget,
  estopResultTargets,
  estopTargetKey,
  formatEstopTargetLabel,
  isSameEstopTarget,
  triggerTopbarEmergencyStop,
} from "../globalEstop.js";
import { pendingStartupEstop } from "../startupEstop.js";
import { sendEstopRequest, trackEstop, warnIfEstopUnanswered } from "../usePageEstop.js";

/**
 * 顶栏急停结果弹窗文案（纯函数，保留全部 9 个结果分支，文案一字不改，shell.md 3.4）。
 *
 * - `outcome.untargeted` 为真且未传 `lateOutcome` 时，返回先弹出的临时提醒（`interim: true`）；
 * - 传入 `lateOutcome` 后，返回补发结果对应的最终弹窗。
 * - 非 `untargeted` 路径返回按展示顺序排列的弹窗条目数组。
 *
 * @param {object} outcome `triggerTopbarEmergencyStop` 返回值
 * @param {{ kind?: string, message?: string }} [lateOutcome] `await outcome.untargeted` 的结果
 * @returns {Array<{ message: string, title: string, tone: string, interim: boolean }>}
 */
function formatTargetPrefixedMessage(label, rawMessage) {
  return label && !rawMessage.includes(label) ? `${label}：${rawMessage}` : rawMessage;
}

function estopResultEntries(outcome, lateOutcome = undefined) {
  if (!outcome || typeof outcome !== "object") return [];

  if (outcome.untargeted) {
    // 一台都没停到：先提示用实体急停，补发的结果回来再顶替
    const several = outcome.kind === "ambiguous";
    const lookupFailed = outcome.kind === "lookup_failed";
    const notice = several
      ? `检测到 ${outcome.jobs.length} 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。`
      : outcome.kind === "none"
        ? "没有找到正在下发的任务。如设备仍在运动或出光，请立即使用实体急停。"
        : "无法查询后端当前任务，其他设备的任务状态未知，不能确认软件急停能否发送。请立即使用实体急停。";
    const title = several ? "多个停止目标" : "停止状态未知";
    if (lateOutcome === undefined) {
      return [{ message: notice, title, tone: "warning", interim: true, target: "" }];
    }
    if (lateOutcome?.kind === "sent") {
      const lookupTail = lookupFailed
        ? "无法查询后端当前任务，其他设备的任务状态未知；"
        : "";
      return [
        {
          message: `${lateOutcome.message || "急停 0x18 已写出"}。${lookupTail}停止尚未确认，请现场检查机床状态；必要时按实体急停。${several ? notice : ""}`,
          title: "已发送急停",
          tone: "warning",
          interim: false,
          target: "",
        },
      ];
    }
    return [
      {
        message: `${notice}\n补发急停没有成功：${lateOutcome?.message || "后端没有说明原因"}`,
        title,
        tone: "error",
        interim: false,
        target: "",
      },
    ];
  }

  const dialogs = [];
  const fallback = outcome.connectedFallback;
  const fallbackSent = fallback?.kind === "sent";
  const fallbackMessage = fallback?.message || (fallbackSent ? "急停 0x18 已写出" : "急停发送失败");
  const connectedLabel = formatEstopTargetLabel(outcome.connectedTarget);
  const connectedKey = estopTargetKey(outcome.connectedTarget);
  const [jobKey = ""] = estopResultTargets(
    outcome.job && { jobId: outcome.job.job_id, target: outcome.job.target },
  );
  const fallbackDetail = formatTargetPrefixedMessage(connectedLabel, fallbackMessage);
  if (fallback && !fallbackSent) {
    const connectedPrefix = connectedLabel ? `当前已连接设备（${connectedLabel}）：` : "当前已连接设备：";
    dialogs.push({
      message: `${connectedPrefix}${fallbackMessage}。请立即使用实体急停，并检查设备连接。`,
      title: "急停未确认",
      tone: "error",
      interim: false,
      target: connectedKey,
    });
  }
  if (outcome.kind === "ambiguous") {
    // A7：“已补发急停 0x18”只在确实成功（fallbackSent）时写；仅 pageHandled 不能证明已写出成功
    const addrTag = connectedLabel ? `（${connectedLabel}）` : "";
    dialogs.push({
      message: fallbackSent
        ? `已向当前已连接设备补发急停 0x18${addrTag}；另检测到 ${outcome.jobs.length} 个可能仍在运行的任务，无法安全地猜测其设备，请在对应任务中按急停；紧急情况使用实体急停。`
        : `检测到 ${outcome.jobs.length} 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。`,
      title: "多个停止目标",
      tone: "warning",
      interim: false,
      target: fallbackSent ? connectedKey : "",
    });
    return dialogs;
  }
  const alsoConnected = fallbackSent ? `；另已向当前已连接设备补发：${fallbackDetail}` : "";
  if (outcome.kind === "failed") {
    // 任何一台任务设备失败都不能被 pageHandled 吞掉；只有同一台设备已被页面认领接手报告时才跳过防重复
    if (!outcome.outcomeTargetClaimed) {
      const failedLabel = formatEstopTargetLabel(outcome.job?.target);
      const rawMessage = outcome.message || "急停发送失败";
      const failedDetail = formatTargetPrefixedMessage(failedLabel, rawMessage);
      dialogs.push({
        message: `${failedDetail}${alsoConnected}。请立即使用实体急停，并检查设备连接。`,
        title: "急停未确认",
        tone: "error",
        interim: false,
        target: jobKey,
      });
    }
    return dialogs;
  }
  if (outcome.kind === "lookup_failed") {
    // A7：任务查询失败时，不论当前已连接设备直发成功、失败还是由页面认领，一律明确提示“其他设备的任务状态未知”
    if (fallbackSent) {
      dialogs.push({
        message: `无法查询后端当前任务，其他设备的任务状态未知；已按当前已连接设备补发：${fallbackDetail}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
        title: outcome.pageHandled ? "停止状态未知" : "已发送急停",
        tone: "warning",
        interim: false,
        target: connectedKey,
      });
    } else {
      dialogs.push({
        message: "无法查询后端当前任务，其他设备的任务状态未知。请现场检查机床状态，必要时请立即使用实体急停。",
        title: "停止状态未知",
        tone: "warning",
        interim: false,
        target: "",
      });
    }
    return dialogs;
  }
  if (outcome.pageHandled) {
    // 页面自己报告结果；已连接设备补发失败、其他设备失败与 lookup_failed 已在上面提示
    return dialogs;
  }
  if (outcome.kind === "sent") {
    const sentLabel = formatEstopTargetLabel(outcome.job?.target);
    const sentDetail = formatTargetPrefixedMessage(sentLabel, outcome.message || "急停 0x18 已写出");
    dialogs.push({
      message: `${sentDetail}${alsoConnected}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
      title: "已发送急停",
      tone: "warning",
      interim: false,
      target: fallbackSent ? [jobKey, connectedKey] : jobKey,
    });
  } else if (fallbackSent) {
    dialogs.push({
      message: `${fallbackDetail}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
      title: "已发送急停",
      tone: "warning",
      interim: false,
      target: connectedKey,
    });
  }
  return dialogs;
}

export function estopResultView(outcome, lateOutcome = undefined) {
  return estopResultEntries(outcome, lateOutcome).map(({ message, title, tone, interim }) => ({
    message,
    title,
    tone,
    interim,
  }));
}

/**
 * 顶栏全局急停编排（【安全】，shell.md 3.4）。
 * press 顺序固定：广播作废 → 提示上一轮没返回 → 忙则记一次重按，否则发送。
 */
export function useGlobalEstop({
  connectionStatusRef,
  getTargetsFn = (path) => getJson(path, { timeoutMs: ESTOP_LOOKUP_TIMEOUT_MS }),
  sendStopFn = sendEstopRequest,
  notifyPageFn = (opts) => requestEmergencyStop(opts),
  announceFn = announceEstopPressed,
  warnUnansweredFn = warnIfEstopUnanswered,
  beginRunFn = beginEstopRun,
  trackFn = trackEstop,
  showResultFn = showEstopResult,
  triggerFn = triggerTopbarEmergencyStop,
} = {}) {
  const estopBusy = useRef(false);
  /** 上一轮没返回时又按下的那一次：`{ target, result, run, startup }`，当时没连着时 `target` 为 null、没有直发。 */
  const pressedAgainRef = useRef(null);
  const latestRunRef = useRef(0);
  const depsRef = useRef(null);
  depsRef.current = {
    connectionStatusRef,
    getTargetsFn,
    sendStopFn,
    notifyPageFn,
    announceFn,
    warnUnansweredFn,
    beginRunFn,
    trackFn,
    showResultFn,
    triggerFn,
  };

  const reportStandaloneDirect = useCallback(async (connectedTarget, directPromise, directRun = undefined) => {
    const deps = depsRef.current;
    const result = await directPromise;
    const label = formatEstopTargetLabel(connectedTarget);
    const target = estopTargetKey(connectedTarget);
    const run = typeof directRun === "number" ? directRun : latestRunRef.current;
    if (result?.kind === "sent") {
      const detail = formatTargetPrefixedMessage(label, result.message || "急停 0x18 已写出");
      await deps.showResultFn(
        `${detail}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
        { run, title: "已发送急停", tone: "warning", ...(target ? { target } : {}) },
      );
    } else {
      const prefix = label ? `当前已连接设备（${label}）：` : "当前已连接设备：";
      await deps.showResultFn(
        `${prefix}${result?.message || "急停发送失败"}。请立即使用实体急停，并检查设备连接。`,
        { run, title: "急停未确认", tone: "error", ...(target ? { target } : {}) },
      );
    }
  }, []);

  const startImmediateDirect = useCallback((connectedTarget) => {
    const deps = depsRef.current;
    return deps.trackFn(async () => {
      try {
        const response = await deps.sendStopFn("/api/safe-action", {
          action: "emergency_stop",
          confirmed: true,
          ...connectedTarget,
        });
        return {
          kind: response?.ok && response?.data?.success ? "sent" : "failed",
          message: typeof response?.data?.result === "string" ? response.data.result : "",
        };
      } catch (error) {
        return {
          kind: "failed",
          message: error instanceof Error ? error.message : String(error),
        };
      }
    });
  }, []);

  // `connectedTarget` 是按下那一刻的快照（没连着为 null），这里和之后都不再读现在的连接
  const runTopbarEstop = useCallback(async (connectedTarget, preSentDirect = null, preAllocatedRun = undefined, startup = null) => {
    const deps = depsRef.current;
    estopBusy.current = true;
    const run = typeof preAllocatedRun === "number" ? preAllocatedRun : deps.beginRunFn();
    latestRunRef.current = run;
    let outcome;
    try {
      outcome = await deps.trackFn(() =>
        deps.triggerFn(deps.getTargetsFn, deps.sendStopFn, deps.notifyPageFn, {
          connectedTarget,
          ...(preSentDirect ? { preSentDirect } : {}),
          ...(startup ? { startup } : {}),
        }),
      );
    } finally {
      // 请求结束即释放，提示框打开期间再次按急停也能立即重发
      estopBusy.current = false;
      // 等返回期间又按过：用最近一次按下时的快照和已直发的 Promise 补做任务查询，既不漏停也不重复多发
      const again = pressedAgainRef.current;
      pressedAgainRef.current = null;
      if (again) void runTopbarEstop(again.target, again.result, again.run, again.startup);
    }
    if (startup && isSameEstopTarget(startup.target, outcome.job?.target)) {
      // 任务就在启动要连的那台上：直发成功或两条路都没成，由 startup 自己提示；只有按任务编号才停下时改由这里提示
      if (outcome.kind !== "sent" || (await startup.result).kind === "sent") return;
      startup.supersede();
    }
    if (outcome.untargeted) {
      for (const dialog of estopResultEntries(outcome)) {
        void deps.showResultFn(dialog.message, {
          run,
          interim: true,
          title: dialog.title,
          tone: dialog.tone,
          target: dialog.target,
        });
      }
      const late = await deps.trackFn(() => outcome.untargeted);
      for (const dialog of estopResultEntries(outcome, late)) {
        await deps.showResultFn(dialog.message, {
          run,
          title: dialog.title,
          tone: dialog.tone,
          target: dialog.target,
        });
      }
      return;
    }
    for (const dialog of estopResultEntries(outcome)) {
      await deps.showResultFn(dialog.message, {
        run,
        title: dialog.title,
        tone: dialog.tone,
        target: dialog.target,
      });
    }
  }, []);

  const press = useCallback(() => {
    const deps = depsRef.current;
    // 先让所有等待确认的操作作废，再走停机；上一次急停请求还没返回时也照样作废
    deps.announceFn();
    deps.warnUnansweredFn();
    const status = deps.connectionStatusRef?.current;
    const connectedTarget = connectedEstopTarget(status);
    // 这次打开后还没连上过机器：立刻按启动要连的那台地址发，补发和提示由它自己负责
    const startup = status?.connected === true ? null : pendingStartupEstop();
    const pressStartup = (run) =>
      startup?.press({ sendStop: deps.sendStopFn, run, track: deps.trackFn, show: deps.showResultFn });
    if (estopBusy.current) {
      // B1：每按一次都立刻向当时连着的设备直发，不受上一轮是否返回影响；任务查询部分仍合并到上一轮结束后
      const previous = pressedAgainRef.current;
      if (previous?.result) {
        void reportStandaloneDirect(previous.target, previous.result, previous.run);
      }
      // 当时没连着也要记下来，补做查询时不能改用后来才连上的设备
      pressedAgainRef.current = { target: null, result: null };
      if (connectedTarget) {
        const run = deps.beginRunFn();
        latestRunRef.current = run;
        pressedAgainRef.current = { target: connectedTarget, result: startImmediateDirect(connectedTarget), run };
      } else if (startup) {
        const run = deps.beginRunFn();
        latestRunRef.current = run;
        pressedAgainRef.current = { target: null, result: null, run, startup: pressStartup(run) };
      }
    } else {
      const run = deps.beginRunFn();
      void runTopbarEstop(connectedTarget, null, run, pressStartup(run));
    }
  }, [reportStandaloneDirect, runTopbarEstop, startImmediateDirect]);

  return { press };
}
