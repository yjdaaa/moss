import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, getJson } from "../api/client.js";
import { EMERGENCY_KINDS, deriveEmergencyAlerts } from "../shared/alerts/emergencyAlerts.js";

function normalizeMachineKey(raw) {
  return String(raw || "")
    .trim()
    .toLowerCase()
    .replace(/^(?:network|serial):/, "");
}

function buildMachineNameMap(machines) {
  const map = new Map();
  if (!Array.isArray(machines)) return map;
  for (const m of machines) {
    const name = typeof m?.display_name === "string" ? m.display_name.trim() : "";
    if (!name) continue;
    const candidates = [
      m.target,
      ...(Array.isArray(m.addresses) ? m.addresses.map((a) => a?.target || a) : []),
    ];
    for (const c of candidates) {
      const k = normalizeMachineKey(c);
      if (k) map.set(k, name);
    }
  }
  return map;
}

/**
 * 全站唯一紧急提醒红条的状态与确认调度 Hook：
 * - 复用 `deriveEmergencyAlerts` 单一纯函数，输出按 1(停稳) > 2(气泵) > 3(报警) 且同类稳定排序的条目；
 * - 按需拉取 `/api/machines` 为多台机器补齐机器友好名（不覆盖或吞掉任何地址）；
 * - 复用既有 `acknowledgeHalt` / `acknowledgeAirOff` / `unlockAlarm` 动作与确认框，
 *   加同步在途锁防重复提交，并将确认失败 / 超时原因就地留在对应条目上。
 */
export function useEmergencyAlerts({
  activeJobs = [],
  airAlerts = [],
  connectionStatus = null,
  homeData = null,
  resolveMachineNameFromRun = null,
} = {}) {
  const orderTrackerRef = useRef(new Map());
  const inFlightRef = useRef(false);
  const [machines, setMachines] = useState([]);
  const [busyId, setBusyId] = useState("");
  const [errorsById, setErrorsById] = useState({});

  const hasRawEmergency =
    (Array.isArray(airAlerts) && airAlerts.length > 0)
    || (Array.isArray(activeJobs) && activeJobs.some((j) => j?.stateUnknown))
    || (connectionStatus?.connected === true && connectionStatus?.liveStatus?.state === "Alarm");

  useEffect(() => {
    if (!hasRawEmergency) return undefined;
    let alive = true;
    void getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).then((res) => {
      if (alive && res?.ok && res.data?.success) {
        setMachines(res.data.result?.machines || []);
      }
    });
    return () => { alive = false; };
  }, [hasRawEmergency]);

  const machineNames = useMemo(() => buildMachineNameMap(machines), [machines]);
  const resolveMachineName = useCallback(
    (target) => {
      const fromRun = resolveMachineNameFromRun?.(target);
      if (fromRun) return fromRun;
      const k = normalizeMachineKey(target);
      return (k && machineNames.get(k)) || "";
    },
    [resolveMachineNameFromRun, machineNames],
  );

  const items = useMemo(
    () =>
      deriveEmergencyAlerts({
        activeJobs,
        airAlerts,
        connectionStatus,
        recentWorks: homeData?.recentWorks || [],
        dryRunEnabled: Boolean(homeData?.dryRunEnabled),
        estopCount: Number(homeData?.estopCount) || 0,
        dismissedStoppedIds: homeData?.dismissedStopped || null,
        resolveMachineName,
        orderTracker: orderTrackerRef.current,
      }),
    [
      activeJobs,
      airAlerts,
      connectionStatus,
      homeData?.recentWorks,
      homeData?.dryRunEnabled,
      homeData?.estopCount,
      homeData?.dismissedStopped,
      resolveMachineName,
    ],
  );

  // 已消失条目的失败提示自动清理
  useEffect(() => {
    const activeIds = new Set(items.map((x) => x.id));
    setErrorsById((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((k) => activeIds.has(k))) return prev;
      const next = {};
      for (const k of keys) {
        if (activeIds.has(k)) next[k] = prev[k];
      }
      return next;
    });
  }, [items]);

  const handleAction = useCallback(
    async (item) => {
      if (!item || inFlightRef.current) return;
      inFlightRef.current = true;
      setBusyId(item.id);
      setErrorsById((prev) => {
        if (!prev[item.id]) return prev;
        const next = { ...prev };
        delete next[item.id];
        return next;
      });
      try {
        let outcome = null;
        if (item.kind === EMERGENCY_KINDS.HALT) {
          outcome = await homeData?.acknowledgeHalt?.({
            ...item.job,
            includesAirOff: Boolean(item.includesAirOff),
            alsoClearsAirOnConfirm: Boolean(item.alsoClearsAirOnConfirm),
          });
        } else if (item.kind === EMERGENCY_KINDS.AIR_OFF) {
          outcome = await homeData?.acknowledgeAirOff?.({
            ...item.alert,
            alsoClearsStopOnConfirm: Boolean(item.alsoClearsStopOnConfirm),
          });
        } else if (item.kind === EMERGENCY_KINDS.ALARM) {
          outcome = await homeData?.unlockAlarm?.();
        }
        if (outcome && outcome.ok === false && !outcome.cancelled && outcome.error) {
          setErrorsById((prev) => ({ ...prev, [item.id]: outcome.error }));
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err || "操作失败，请重试");
        setErrorsById((prev) => ({ ...prev, [item.id]: msg }));
      } finally {
        inFlightRef.current = false;
        setBusyId("");
      }
    },
    [homeData],
  );

  return {
    items,
    busyId,
    errorsById,
    unlockDisabled: Boolean(homeData?.unlockDisabled),
    unlockDisabledReason: homeData?.unlockDisabledReason || "",
    onAction: handleAction,
  };
}
