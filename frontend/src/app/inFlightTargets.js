import { showEstopResult } from "../appDialog.js";
import { connectedEstopTarget, estopResultTargets, withConnectedEstopTarget } from "../globalEstop.js";
import { usePageEmergencyStop } from "../usePageEstop.js";

/**
 * 模块级在途加工急停目标登记表（【安全】，shell.md 3.5）。
 *
 * 画板、工作台以及新版开刻弹层提交任务后，立刻把 `{ jobId, target }` 登记到这里；
 * 即使提交组件随后收起 / 切页卸载，或 SD 卡脱机加工已脱离后端活动作业表，
 * App 级挂着的一次 `usePageEmergencyStop` 仍能认领原设备目标并写出 0x18。
 * 语义与画板隐藏急停保持一致：`consume: false`，不抢占当前可见页面的另一台设备。
 */
const targets = new Map();

function normalizeJobId(jobId) {
  return typeof jobId === "string" ? jobId.trim() : "";
}

/** 登记或更新一个在途任务的急停目标；同一 jobId 已有有效目标时不被空目标覆盖。 */
export function trackInFlight(jobId, target = null) {
  const id = normalizeJobId(jobId);
  if (!id) return false;
  const existing = targets.get(id);
  const nextTarget = target || existing?.target || null;
  targets.set(id, { jobId: id, target: nextTarget });
  return true;
}

/** 任务明确被拒或到达终态（completed / failed / cancelled / 人工确认停稳）后结清登记。 */
export function settleInFlight(jobId) {
  const id = normalizeJobId(jobId);
  if (!id) return false;
  return targets.delete(id);
}

/** 读取当前所有在途目标上下文，默认 `consume: false`（不抢占当前可见页面）。 */
export function inFlightContexts({ consume = false } = {}) {
  return Array.from(targets.values(), ({ jobId, target }) => ({
    jobId,
    target,
    consume,
  }));
}

/**
 * 新外壳 App 级组合上下文：全部在途目标（`consume: false`）+ 当前弹层目标与实际已连接设备。
 */
export function appEstopContexts({
  overlayContext = null,
  connectionStatus = null,
  connectedTarget = connectedEstopTarget(connectionStatus),
} = {}) {
  const list = inFlightContexts({ consume: false });
  const active = withConnectedEstopTarget(overlayContext, connectedTarget);
  return [...list, ...active];
}

/** 仅供测试清理模块级登记表。 */
export function clearInFlightTargets() {
  targets.clear();
}

function defaultReportInFlightEstop(outcome, run, contexts) {
  const sent = outcome?.kind === "sent";
  const message = sent
    ? `${outcome.message || "急停 0x18 已发送"}。软件急停不代表物理停机，请到设备旁确认；必要时按实体急停。`
    : `${outcome?.message || "急停发送失败"}。请立即使用实体急停，并检查设备连接。`;
  void showEstopResult(message, {
    run,
    title: sent ? "已发送急停" : "急停未确认",
    tone: sent ? "warning" : "error",
    target: estopResultTargets(contexts),
  });
}

/**
 * App 级在途任务急停兜底注册：
 * - 旧外壳传空参数时只认领 `inFlightContexts()`（不干扰旧页面各自的急停与已连接兜底）；
 * - 新外壳传入 `{ getOverlayContext, connectionStatusRef }` 时合并当前弹层与已连接设备。
 */
export function useInFlightEstop({
  getOverlayContext = null,
  connectionStatusRef = null,
  report = defaultReportInFlightEstop,
} = {}) {
  return usePageEmergencyStop(
    ({ connectedTarget }) =>
      getOverlayContext || connectionStatusRef
        ? appEstopContexts({
            overlayContext: typeof getOverlayContext === "function" ? getOverlayContext() : null,
            connectionStatus: connectionStatusRef?.current ?? null,
            connectedTarget,
          })
        : inFlightContexts({ consume: false }),
    report,
  );
}
