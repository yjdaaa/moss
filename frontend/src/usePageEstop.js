import { useCallback, useEffect, useRef } from "react";
import { postJson } from "./api/client.js";
import { announceEstopPressed, onEmergencyStop, onEstopPressed } from "./estopBus.js";
import {
  createPageEstopResponder,
  ESTOP_SEND_TIMEOUT_MS,
  mergePageEstopOutcomes,
  stopPageTarget,
} from "./globalEstop.js";

/** 急停写出请求：只走 `/api/safe-action`，带短时限，挂起时也能尽快轮到下一条通道（2026-11-05）。 */
export function sendEstopRequest(path, body) {
  return postJson(path, body, { timeoutMs: ESTOP_SEND_TIMEOUT_MS });
}

/** 急停按下时放弃本弹窗里还没发出去的操作；`handler` 只收起界面，不发任何请求。 */
export function useEstopAbandon(handler) {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => onEstopPressed(() => latest.current?.()), []);
}

/**
 * 页面急停（工作台 / 画板 / 数字孪生共用，2026-11-05）：
 * - `getContext()` 返回 `{ jobId, target }`（`target` 为 `estopTargetArgs` 形状或 null），或这样的数组（如再加上
 *   `withConnectedEstopTarget` 补的实际已连接设备）：按钮并行向每个目标发急停，结果合并后报告一次；
 * - `report(outcome)` 展示 `stopPageTarget` 的结果；
 * - 返回的函数供页面急停按钮直接调用；同时注册顶栏急停事件，按同一机制补发 0x18。
 * 不加确认框：急停路径不得多一步。
 */
export function usePageEmergencyStop(getContext, report) {
  const latest = useRef({ getContext, report });
  latest.current = { getContext, report };

  const run = useCallback(async (context) => {
    const outcome = await stopPageTarget(sendEstopRequest, context || {});
    await latest.current.report?.(outcome);
    return outcome;
  }, []);

  useEffect(
    () => onEmergencyStop(createPageEstopResponder(() => latest.current.getContext?.(), run), globalThis.window, { byTarget: true }),
    [run],
  );

  // 按钮 onClick 会传入事件对象，这里忽略参数、每次读取最新的页面目标
  return useCallback(async () => {
    announceEstopPressed();
    const contexts = [latest.current.getContext?.() || {}]
      .flat()
      .filter((context) => context && ((typeof context.jobId === "string" && context.jobId.trim()) || context.target));
    if (contexts.length <= 1) return run(contexts[0] || {});
    const outcome = mergePageEstopOutcomes(
      await Promise.all(contexts.map((context) => stopPageTarget(sendEstopRequest, context))),
    );
    await latest.current.report?.(outcome);
    return outcome;
  }, [run]);
}
