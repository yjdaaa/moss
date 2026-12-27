import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, getJson } from "../../api/client.js";
import {
  MACHINE_MOTION_EVENT,
  WORKSPACE_LIMITS_EVENT,
  backendTargetMatchesLocal,
  connectedTargetMismatch,
  connectionTargetKey,
  isHostSerialAvailable,
  readWorkspaceLimitsStore,
  resolveWorkspaceLimitsForTarget,
} from "../../shared/device/deviceConnection.js";
import {
  machineMotionPayload,
  rasterScanSignature,
  readFillSettings,
  readMachineMotionStore,
  resolveMachineMotionForTarget,
  subscribeFillSettingsUpdated,
} from "../../shared/materials/fillOptions.js";
import { findRegisteredMachine, linkCheckTarget, linkMachineName } from "../../shared/device/linkCheck.js";
import {
  MACHINE_PROFILE_EVENT,
  readFillSettingsWithMachineCalibration,
} from "../../shared/device/machineProfileSync.js";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";

/**
 * 当前选中/连接的机器上下文 hook（material.md §3.2）：
 * 统一计算当前连接表单、规范目标、是否真连着这台、机器名册命中、有效行程、运动参数与填充设置。
 * 没连上时 `registeredMachine` 恒为 null，避免拿旧机器的实测值糊弄用户。
 * 所有返回对象均按原始值记忆化，避免传递给下游 hook 时诱发无限重渲染。
 */
export function useCurrentMachine(
  connectionStatus = null,
  { respectHostSerial = false, autoFetchMachines = true } = {},
) {
  const {
    connectionMode,
    networkHost,
    telnetPort,
    serialPort,
    baudrate,
  } = useDeviceConnection();

  const effectiveMode = respectHostSerial && !isHostSerialAvailable()
    ? "network"
    : connectionMode;

  const form = useMemo(
    () => ({
      connection_mode: effectiveMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    }),
    [effectiveMode, serialPort, baudrate, networkHost, telnetPort],
  );

  const formRef = useRef(form);
  formRef.current = form;

  const target = useMemo(() => linkCheckTarget(form), [form]);
  const targetKey = useMemo(() => connectionTargetKey(form), [form]);
  const connected = Boolean(
    connectionStatus?.connected
    && Boolean(target)
    && (
      !connectionStatus.targetKey
      || (Boolean(targetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, targetKey))
    ),
  );
  const mismatch = useMemo(
    () => connectedTargetMismatch(connectionStatus, form),
    [connectionStatus, form],
  );

  const [machines, setMachines] = useState(null);
  const [machinesError, setMachinesError] = useState("");
  const mountedRef = useRef(true);
  const fetchSeqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refreshMachines = useCallback(async () => {
    const seq = ++fetchSeqRef.current;
    const res = await getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (!mountedRef.current || seq !== fetchSeqRef.current) return null;
    if (res.ok && res.data?.success) {
      setMachinesError("");
      setMachines(res.data.result);
      return res.data.result;
    }
    setMachinesError(`读取机器档案失败：${res.data?.result || `HTTP ${res.status || 0}`}（仍可查看通用材料库）`);
    return null;
  }, []);

  useEffect(() => {
    if (!autoFetchMachines) return undefined;
    if (!connected) {
      setMachinesError("");
      return undefined;
    }
    void refreshMachines();
    return undefined;
  }, [autoFetchMachines, connected, target, connectionStatus?.connected, connectionStatus?.targetKey, refreshMachines]);

  const registeredMachine = useMemo(() => {
    if (!connected || !target) return null;
    return findRegisteredMachine(machines, target);
  }, [connected, target, machines]);

  const connectedMachineForModal = useMemo(
    () => (registeredMachine && target ? { ...registeredMachine, target } : null),
    [registeredMachine, target],
  );

  const machineLabel = useMemo(() => {
    if (!connected || !target) return "";
    return linkMachineName(null, target, registeredMachine || connectionStatus?.machine);
  }, [connected, target, registeredMachine, connectionStatus?.machine]);

  const [workspaceLimitsStore, setWorkspaceLimitsStore] = useState(() => readWorkspaceLimitsStore());
  const [machineMotionStore, setMachineMotionStore] = useState(() => readMachineMotionStore());
  const [fillSettings, setFillSettings] = useState(() =>
    readFillSettingsWithMachineCalibration(readFillSettings, form),
  );

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onLimits = (e) => {
      if (e?.detail) setWorkspaceLimitsStore(e.detail);
      else setWorkspaceLimitsStore(readWorkspaceLimitsStore());
    };
    const onMotion = (e) => {
      if (e?.detail) setMachineMotionStore(e.detail);
      else setMachineMotionStore(readMachineMotionStore());
    };
    const refreshFill = () => {
      setFillSettings(readFillSettingsWithMachineCalibration(readFillSettings, formRef.current));
    };
    const onProfile = () => {
      setWorkspaceLimitsStore(readWorkspaceLimitsStore());
      setMachineMotionStore(readMachineMotionStore());
      refreshFill();
    };
    const unsubscribeFill = subscribeFillSettingsUpdated(refreshFill);
    window.addEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
    window.addEventListener(MACHINE_MOTION_EVENT, onMotion);
    window.addEventListener(MACHINE_PROFILE_EVENT, onProfile);
    return () => {
      unsubscribeFill();
      window.removeEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
      window.removeEventListener(MACHINE_MOTION_EVENT, onMotion);
      window.removeEventListener(MACHINE_PROFILE_EVENT, onProfile);
    };
  }, []);

  useEffect(() => {
    setFillSettings(readFillSettingsWithMachineCalibration(readFillSettings, formRef.current));
  }, [targetKey]);

  const limits = useMemo(
    () => resolveWorkspaceLimitsForTarget(workspaceLimitsStore, form),
    [workspaceLimitsStore, form],
  );
  const machineMotion = useMemo(
    () => resolveMachineMotionForTarget(machineMotionStore, form),
    [machineMotionStore, form],
  );
  const motionPayload = useMemo(
    () => machineMotionPayload(fillSettings, machineMotion),
    [fillSettings, machineMotion],
  );
  const workAreaSig = `${limits.x_travel_mm}x${limits.y_travel_mm}`;
  const motionSig = useMemo(() => JSON.stringify(motionPayload), [motionPayload]);
  const fillSig = useMemo(() => rasterScanSignature(fillSettings), [fillSettings]);

  return useMemo(
    () => ({
      form,
      connectionMode: effectiveMode,
      networkHost,
      telnetPort,
      serialPort,
      baudrate,
      target,
      targetKey,
      connected,
      mismatch,
      machines,
      machinesError,
      setMachines,
      setMachinesError,
      refreshMachines,
      registeredMachine,
      connectedMachineForModal,
      machineLabel,
      limits,
      machineMotion,
      motionPayload,
      fillSettings,
      workAreaSig,
      motionSig,
      fillSig,
    }),
    [
      form,
      effectiveMode,
      networkHost,
      telnetPort,
      serialPort,
      baudrate,
      target,
      targetKey,
      connected,
      mismatch,
      machines,
      machinesError,
      refreshMachines,
      registeredMachine,
      connectedMachineForModal,
      machineLabel,
      limits,
      machineMotion,
      motionPayload,
      fillSettings,
      workAreaSig,
      motionSig,
      fillSig,
    ],
  );
}
