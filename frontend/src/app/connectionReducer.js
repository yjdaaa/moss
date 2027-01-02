import { backendTargetMatchesLocal } from "../shared/device/deviceConnection.js";
import { normalizeLiveMachineStatus } from "../state/hardwareStatus.js";

function sameLiveStatus(a, b) {
  if (!a && !b) return true;
  if (!a || !b) return false;
  return (
    a.raw === b.raw
    && a.state === b.state
    && a.unlock_token === b.unlock_token
    && a.local_active === b.local_active
    && a.deferred_handshake === b.deferred_handshake
  );
}

function verifiedAirForTarget(verifiedCaps, targetKey) {
  if (!verifiedCaps?.target_key || !verifiedCaps?.air_assist || !targetKey) return undefined;
  if (
    !backendTargetMatchesLocal(verifiedCaps.target_key, targetKey, {
      allowEmptyLocalTarget: false,
    })
  ) {
    return undefined;
  }
  return verifiedCaps.air_assist;
}

/**
 * `/api/system/info` 响应归约到本地连接状态（纯函数，shell.md 3.2）。
 *
 * @param {object} cur 当前前端 connectionStatus
 * @param {object} info `/api/system/info` 的 result
 * @param {{ reqStartedAt?: number, localTargetKey?: string, lastDisconnectAt?: number, now?: number }} [meta]
 * @returns {{ next: object, log: { tag: string, message: string, level: string } | null, lastDisconnectAt: number }}
 */
export function reduceConnection(
  cur,
  info,
  { reqStartedAt = Date.now(), localTargetKey = "", lastDisconnectAt = 0, now = Date.now() } = {},
) {
  if (!info || typeof info !== "object") {
    return { next: cur, log: null, lastDisconnectAt };
  }

  if (info.laser_connected === false) {
    const newerThanLocalCheck = !cur?.checkedAt || reqStartedAt > Number(cur.checkedAt);
    const disconnectAtMs = Number(info.laser_disconnect_at_ms) || 0;
    const disconnectTargetKey = typeof info.laser_disconnect_target_key === "string"
      ? info.laser_disconnect_target_key.trim()
      : "";
    const wasSessionOnline = Boolean(cur?.connected || cur?.syncedOffline);
    const targetMatches =
      !disconnectTargetKey
      || (cur?.targetKey
        ? backendTargetMatchesLocal(disconnectTargetKey, cur.targetKey, { allowEmptyLocalTarget: true })
        : backendTargetMatchesLocal(disconnectTargetKey, localTargetKey, {
            allowEmptyLocalTarget: true,
          }));

    if (disconnectAtMs > 0 && disconnectAtMs > lastDisconnectAt) {
      if (!wasSessionOnline) {
        // 页面首次挂载或刷新前早已发生的历史掉线：仅消化时间戳，不误亮本次故障红灯、不阻断 600ms 启动自动握手
        return { next: cur, log: null, lastDisconnectAt: disconnectAtMs };
      }
      if (newerThanLocalCheck && targetMatches) {
        const reason = info.laser_disconnect_reason || "设备连接已断开";
        return {
          next: {
            connected: false,
            checkedAt: now,
            targetKey: disconnectTargetKey || cur?.targetKey || localTargetKey,
            summary: reason,
          },
          log: { tag: "DEVICE", message: reason, level: "warn" },
          lastDisconnectAt: disconnectAtMs,
        };
      }
      if (cur?.connected && newerThanLocalCheck) {
        return {
          next: {
            connected: false,
            summary: "未连接",
            syncedOffline: true,
          },
          log: null,
          lastDisconnectAt,
        };
      }
    } else if (cur?.connected && newerThanLocalCheck) {
      return {
        next: {
          connected: false,
          summary: "未连接",
          syncedOffline: true,
        },
        log: null,
        lastDisconnectAt,
      };
    }
    return { next: cur, log: null, lastDisconnectAt };
  }

  if (info.laser_connected === true) {
    const newerThanLocalCheck = !cur?.checkedAt || reqStartedAt > Number(cur.checkedAt);
    const connectedTargetKey = typeof info.laser_connected_target_key === "string"
      ? info.laser_connected_target_key.trim()
      : "";
    const nextLive = normalizeLiveMachineStatus(info.laser_live_status);
    const matchedVerifiedAir = !nextLive?.deferred_handshake
      ? verifiedAirForTarget(info.verified_connection_capabilities, connectedTargetKey)
      : undefined;

    if (!cur?.connected && newerThanLocalCheck && connectedTargetKey) {
      // 以后端报告的实际连接 target_key 为准（例如另一客户端连上了设备），避免急停发错或漏发
      return {
        next: {
          connected: true,
          checkedAt: now,
          mode: connectedTargetKey.startsWith("serial:") ? "serial" : "network",
          targetKey: connectedTargetKey,
          summary: "已连接",
          syncedOffline: false,
          liveStatus: nextLive,
          ...(matchedVerifiedAir ? { airAssist: matchedVerifiedAir } : {}),
          ...(nextLive?.deferred_handshake ? { deferredHandshake: true } : {}),
        },
        log: null,
        lastDisconnectAt,
      };
    }

    if (cur?.connected) {
      const sameTarget =
        !connectedTargetKey
        || backendTargetMatchesLocal(connectedTargetKey, cur.targetKey || localTargetKey, {
          allowEmptyLocalTarget: true,
        });
      if (!sameTarget) {
        if (!newerThanLocalCheck) {
          return { next: cur, log: null, lastDisconnectAt };
        }
        // 别的客户端已切换连接到另一台设备：立即切到后端报告的 target_key，并清掉旧设备的能力缓存
        return {
          next: {
            connected: true,
            checkedAt: now,
            mode: connectedTargetKey.startsWith("serial:") ? "serial" : "network",
            targetKey: connectedTargetKey,
            summary: "已连接",
            syncedOffline: false,
            liveStatus: nextLive,
            ...(matchedVerifiedAir ? { airAssist: matchedVerifiedAir } : {}),
            ...(nextLive?.deferred_handshake ? { deferredHandshake: true } : {}),
          },
          log: null,
          lastDisconnectAt,
        };
      }
      const liveUnchanged = sameLiveStatus(cur.liveStatus || null, nextLive);
      const airChanged = Boolean(
        matchedVerifiedAir
        && (cur.airAssist?.state !== matchedVerifiedAir.state
          || cur.airAssist?.command !== matchedVerifiedAir.command),
      );
      const clearedDeferred = Boolean(cur.deferredHandshake && nextLive && !nextLive.deferred_handshake);
      const needsTargetKey = Boolean(connectedTargetKey && !cur.targetKey);
      if (liveUnchanged && !airChanged && !clearedDeferred && !needsTargetKey) {
        return { next: cur, log: null, lastDisconnectAt };
      }
      return {
        next: {
          ...cur,
          ...(needsTargetKey
            ? {
                targetKey: connectedTargetKey,
                mode: connectedTargetKey.startsWith("serial:") ? "serial" : "network",
              }
            : {}),
          liveStatus: nextLive,
          ...(clearedDeferred ? { deferredHandshake: false } : {}),
          ...(airChanged ? { airAssist: matchedVerifiedAir } : {}),
        },
        log: null,
        lastDisconnectAt,
      };
    }
  }

  return { next: cur, log: null, lastDisconnectAt };
}

/**
 * 任务进行中或存在待确认停止任务时，顶栏硬件胶囊显式展示“状态未知”而非假装仍在线（A3）。
 */
export function derivePillStatus(connectionStatus, { activeJobCount = null, activeJobsCount = 0 } = {}) {
  const hasInflightJob = Boolean(activeJobCount) || activeJobsCount > 0;
  const pillStatus =
    connectionStatus?.connected === true && hasInflightJob
      ? {
          ...connectionStatus,
          connected: null,
          summary: "任务进行中或待确认停机，暂停空闲在线检测",
        }
      : connectionStatus;
  return { hasInflightJob, pillStatus };
}
