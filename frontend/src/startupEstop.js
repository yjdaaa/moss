import { showEstopResult } from "./appDialog.js";
import { connectionTargetKey, readUnifiedConnection } from "./deviceConnection.js";
import { estopTargetArgs, estopTargetFromDescription, estopTargetKey, formatEstopTargetLabel } from "./globalEstop.js";

/**
 * 还没连上机器时按急停（用户 2026-12-26 拍板“连上再发”，技术书 r142）。
 *
 * 这次打开后没连上过任何机器、保存的地址也没改过时，急停立刻带上启动时要自动连接的那台地址发出，
 * 由后端连上就写 0x18，不等握手；没发成则等启动时那一次自动连接，它连上就补发一次。
 * 只认那一次自动连接的结果：它失败、被取消或被别的连接抢先，这次按下就作废，以后手动连上绝不补发。
 */
export function createStartupEstop(form) {
  const targetKey = connectionTargetKey(form);
  const target = estopTargetArgs(form);
  let offered = Boolean(target);
  let everConnected = false;
  let withdrawn = false;
  let presses = 0;
  let resolveProbe;
  const probe = new Promise((resolve) => {
    resolveProbe = resolve;
  });
  let probeSettled = false;
  const inFlight = new Set();

  const settleProbe = (connected) => {
    probeSettled = true;
    resolveProbe(connected);
  };
  const withdraw = () => {
    offered = false;
    withdrawn = true;
    settleProbe(false);
  };

  const send = async (sendStop) => {
    try {
      const response = await sendStop("/api/safe-action", {
        action: "emergency_stop",
        confirmed: true,
        startup_target: true,
        ...target,
      });
      return {
        kind: response?.ok && response?.data?.success ? "sent" : "failed",
        message: typeof response?.data?.result === "string" ? response.data.result : "",
        // 后端其实连着别的机器时会改发给那台，提示以后端答的为准
        target: estopTargetFromDescription(response?.data?.target) || target,
      };
    } catch (error) {
      return { kind: "failed", message: error instanceof Error ? error.message : String(error), target };
    }
  };

  return {
    /** 启动自动连接的结果；只有第一次有效。 */
    settleProbe,
    /** 用户改了地址：不再按启动地址发，等着补发的也作废。 */
    withdraw,
    /** 自动连接先让正在发的急停用完连接，免得两边抢同一台机器。 */
    idle: () => Promise.all(inFlight),
    addressChanged: (nextForm) => connectionTargetKey(nextForm) !== targetKey,
    observeConnection(connected) {
      if (connected) {
        everConnected = true;
        offered = false;
        settleProbe(false);
      } else if (everConnected) {
        withdrawn = true;
      }
    },
    canPress: () => offered && connectionTargetKey(readUnifiedConnection()) === targetKey,
    /**
     * 立刻发一次；返回 `{ target, result, done, supersede }`：`result` 是直发结果，`done` 是补发和提示都结束后的最终结果，
     * `supersede()` 表示这台已由别的通道停下，不再补发、不再提示。
     */
    press({ sendStop, run, track, show = showEstopResult }) {
      presses += 1;
      const press = presses;
      const direct = track(() => send(sendStop));
      inFlight.add(direct);
      void direct.finally(() => inFlight.delete(direct));
      // 又按了一次就由新的那次负责补发和提示
      const superseded = () => press !== presses;

      const report = (outcome, connectedByProbe) => {
        const label = formatEstopTargetLabel(outcome.target);
        const options = { run, target: estopTargetKey(outcome.target) };
        if (outcome.kind === "sent") {
          const sent = outcome.message || "急停 0x18 已写出";
          void show(
            `${sent.includes(label) ? sent : `${label}：${sent}`}。停止尚未确认，请现场检查机床状态；必要时按实体急停。`,
            { ...options, title: "已发送急停", tone: "warning" },
          );
          return;
        }
        const reason = outcome.message ? `\n原因：${outcome.message}` : "";
        void show(
          `${connectedByProbe ? `已连上 ${label}，但` : `没连上 ${label}，`}急停没有发出去，请按机器上的实体急停。${reason}`,
          { ...options, title: "急停没有发出去", tone: "error" },
        );
      };

      const finish = async () => {
        let outcome = await direct;
        if (superseded()) return outcome;
        let connectedByProbe = false;
        if (outcome.kind !== "sent" && estopTargetKey(outcome.target) === estopTargetKey(target)) {
          if (!probeSettled) {
            const label = formatEstopTargetLabel(target);
            void show(
              `没连上 ${label}，急停还没有发出去，请马上按机器上的实体急停。正在自动连接，一连上就立刻补发。`,
              { run, interim: true, title: "急停还没有发出去", tone: "error", target: estopTargetKey(target) },
            );
          }
          connectedByProbe = (await probe) && !withdrawn;
          if (superseded()) return outcome;
          if (connectedByProbe) {
            outcome = await track(() => send(sendStop));
            if (superseded()) return outcome;
          }
        }
        report(outcome, connectedByProbe);
        return outcome;
      };

      return {
        target,
        result: direct,
        done: finish(),
        supersede: () => {
          if (!superseded()) presses += 1;
        },
      };
    },
  };
}

let current = null;

/** 外壳挂载时登记，返回注销函数。 */
export function installStartupEstop(startup) {
  current = startup;
  return () => {
    if (current === startup) current = null;
  };
}

/** 现在按急停该走“连上再发”就返回它，否则为 null（已连着、断开过或改过地址都按原规则）。 */
export function pendingStartupEstop() {
  return current?.canPress() ? current : null;
}
