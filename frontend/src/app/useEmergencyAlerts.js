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
 * - 复用既有 `confirmEmergency` / `unlockAlarm` 动作与确认框，
 *   加同步在途锁防重复提交，停稳和气泵的错误留在对应条目，解锁失败只显示一次短提示。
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
  // 解锁期间轮询可能读到 Run，提示独立于报警条的生命周期。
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
      const unlock = item.kind === EMERGENCY_KINDS.ALARM;
      inFlightRef.current = true;
      setBusyId(item.id);
      if (unlock) setUnlockNotice(null);
      setErrorsById((prev) => {
        if (!prev[item.id]) return prev;
        const next = { ...prev };
        delete next[item.id];
        return next;
      });
      const showFailure = ({ error, timedOut, stateChanged }) => {
        if (!unlock) {
          setErrorsById((prev) => ({ ...prev, [item.id]: error }));
          return;
        }
        const title = timedOut
          ? "刚才的解锁不知道有没有执行，请到机器旁确认"
          : `刚才的解锁${stateChanged ? "没有执行" : "未能确认成功"}：${error}`;
        setUnlockNotice({ title, detail: item.machineLabel });
      };
      try {
        const outcome = unlock ? await homeData.unlockAlarm(item) : await homeData.confirmEmergency(item);
        if (outcome?.ok === false && !outcome.cancelled && outcome.error) showFailure(outcome);
      } catch (err) {
        showFailure({ error: err instanceof Error ? err.message : String(err || "操作失败，请重试") });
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
    unlockNotice,
    unlockDisabled: Boolean(homeData?.unlockDisabled),
    unlockDisabledReason: homeData?.unlockDisabledReason || "",
    onAction: handleAction,
  };
}
