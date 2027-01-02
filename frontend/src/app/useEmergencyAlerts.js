import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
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
 * - 复用既有 `confirmEmergency` / `unlockAlarm` 动作与确认框，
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
  const inFlightRef = useRef(null);
  const [machines, setMachines] = useState([]);
  const [busyId, setBusyId] = useState("");
  const [errorsById, setErrorsById] = useState({});
  // 复查得到 Idle 或断线时，重读可能先于 409 响应移走报警条。
  const [unlockNotice, setUnlockNotice] = useState(null);
  useEffect(() => {
    if (!unlockNotice) return undefined;
    const timer = setTimeout(() => setUnlockNotice(null), 6000);
    return () => clearTimeout(timer);
  }, [unlockNotice]);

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
        estopCount: Number(homeData?.estopCount) || 0,
        resolveMachineName,
        orderTracker: orderTrackerRef.current,
      }),
    [
      activeJobs,
      airAlerts,
      connectionStatus,
      homeData?.estopCount,
      resolveMachineName,
    ],
  );

  // 同机再次报警会沿用同一个 id。原条一旦移走，迟到的结果不能再写回该 id。
  useLayoutEffect(() => {
    const activeIds = new Set(items.map((x) => x.id));
    const pending = inFlightRef.current;
    if (pending && !activeIds.has(pending.id)) pending.removed = true;
    if (unlockNotice && activeIds.has(unlockNotice.id)) setUnlockNotice(null);
    setErrorsById((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((k) => activeIds.has(k))) return prev;
      const next = {};
      for (const k of keys) {
        if (activeIds.has(k)) next[k] = prev[k];
      }
      return next;
    });
  }, [items, unlockNotice]);

  const handleAction = useCallback(
    async (item) => {
      if (!item || inFlightRef.current) return;
      const pending = { id: item.id, removed: false };
      inFlightRef.current = pending;
      setBusyId(item.id);
      setUnlockNotice(null);
      setErrorsById((prev) => {
        if (!prev[item.id]) return prev;
        const next = { ...prev };
        delete next[item.id];
        return next;
      });
      try {
        const outcome = item.kind === EMERGENCY_KINDS.ALARM
          ? await homeData.unlockAlarm(item)
          : await homeData.confirmEmergency(item);
        if (outcome && outcome.ok === false && !outcome.cancelled && outcome.error) {
          if (!pending.removed) {
            setErrorsById((prev) => ({ ...prev, [item.id]: outcome.error }));
          } else if (outcome.stateChanged) {
            setUnlockNotice({ id: item.id, title: outcome.error, detail: item.machineLabel, tone: "warn" });
          }
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err || "操作失败，请重试");
        if (!pending.removed) setErrorsById((prev) => ({ ...prev, [item.id]: msg }));
      } finally {
        inFlightRef.current = null;
        setBusyId("");
      }
    },
    [homeData],
  );

  return {
    items,
    busyId,
    errorsById,
    unlockNotice: unlockNotice && !items.some((item) => item.id === unlockNotice.id) ? unlockNotice : null,
    dismissUnlockNotice: () => setUnlockNotice(null),
    unlockDisabled: Boolean(homeData?.unlockDisabled),
    unlockDisabledReason: homeData?.unlockDisabledReason || "",
    onAction: handleAction,
  };
}
