import { useCallback, useEffect, useMemo, useRef } from "react";
import { postJson } from "../api/client.js";
import {
  channelTargetKeys,
  connectedChannelTargetChanged,
  disconnectControllerConnection,
  emitDeviceLog,
  formatNetworkTargetHost,
  normalizeSerialPort,
  probeControllerConnection,
  readUnifiedConnection,
  shouldAutoDisconnectOnFormChange,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
} from "../deviceConnection.js";
import { drawTargetReady } from "../drawConnection.js";
import { writeMachineMotion } from "../fillOptions.js";
import {
  applyAuthoritativeMachineProfilesSnapshot,
  clearTargetMachineProfile,
} from "../machineProfileSync.js";
import { createStartupEstop, installStartupEstop } from "../startupEstop.js";
import { useDeviceConnection } from "../useDeviceConnection.js";

/**
 * 启动静默握手 + 全局连接目标变更复位与按需断开（shell.md 3.3）。
 */
export function useConnectionLifecycle({
  connectionStatusRef,
  setConnectionStatus,
  canEditOperatorSettingsRef,
  targetKeyRef: externalTargetKeyRef = null,
  probeDelayMs = 600,
  postJsonFn = postJson,
} = {}) {
  const startupProbeRef = useRef({ done: false, cancelled: false, timer: null });
  const postJsonRef = useRef(postJsonFn);
  postJsonRef.current = postJsonFn;
  const setStatusRef = useRef(setConnectionStatus);
  setStatusRef.current = setConnectionStatus;

  // 启动时要自动连接的那台，供还没连上时按的急停使用（须先于下面的自动握手登记）
  const startupEstopRef = useRef(null);
  useEffect(() => {
    startupEstopRef.current ??= createStartupEstop(readUnifiedConnection());
    return installStartupEstop(startupEstopRef.current);
  }, []);
  const connected = connectionStatusRef?.current?.connected === true;
  useEffect(() => startupEstopRef.current.observeConnection(connected), [connected]);

  const cancelStartupProbe = useCallback(() => {
    startupEstopRef.current?.settleProbe(false);
    startupProbeRef.current.cancelled = true;
    if (startupProbeRef.current.timer !== null) {
      clearTimeout(startupProbeRef.current.timer);
      startupProbeRef.current.timer = null;
    }
  }, []);

  // 应用启动后单次静默握手（恢复原有便利功能）：
  // 仅在首次启动、尚未探测过、未打开连接面板且已存在保存好的有效连接目标时，600ms 后静默握手一次；切页不重复。
  useEffect(() => {
    const probeState = startupProbeRef.current;
    if (probeState.done || probeState.cancelled) return undefined;
    let disposed = false;
    probeState.timer = setTimeout(async () => {
      probeState.timer = null;
      if (disposed || probeState.done || probeState.cancelled) return;
      probeState.done = true;
      const startupEstop = startupEstopRef.current;
      await startupEstop.idle();
      const saved = readUnifiedConnection();
      if (disposed || probeState.cancelled || connectionStatusRef?.current?.checkedAt || !drawTargetReady(saved)) {
        startupEstop.settleProbe(false);
        return;
      }
      const outcome = await probeControllerConnection(postJsonRef.current, saved);
      if (disposed || probeState.cancelled || connectionStatusRef?.current?.checkedAt) {
        startupEstop.settleProbe(false);
        return;
      }
      const current = readUnifiedConnection();
      const sameTarget = saved.connection_mode === current.connection_mode
        && (saved.connection_mode === "serial"
          ? saved.port === current.port && String(saved.baudrate) === String(current.baudrate)
          : saved.network_host.trim() === current.network_host.trim()
            && String(saved.network_telnet_port) === String(current.network_telnet_port));
      if (!sameTarget) {
        startupEstop.withdraw();
        return;
      }
      // 先放行等着补发的急停，再更新界面
      startupEstop.settleProbe(outcome.connected);
      setStatusRef.current?.(outcome.status);
      if (outcome.connected) {
        if (!outcome.deferredHandshake) {
          if (outcome.machineProfiles) {
            applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
          }
          const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, saved, undefined, outcome.handshakeMeta);
          if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
            void clearTargetMachineProfile(saved);
          }
          syncHardwareMachineFeatures(outcome.status?.features ?? null, saved);
          writeMachineMotion(outcome.machineLimits, saved);
        }
        emitDeviceLog("DEVICE", outcome.text, outcome.logLevel || "ok");
      }
    }, probeDelayMs);
    return () => {
      disposed = true;
      if (probeState.timer !== null) {
        clearTimeout(probeState.timer);
        probeState.timer = null;
      }
    };
  }, [connectionStatusRef, probeDelayMs]);

  // 全局监听统一连接目标变化：在任意页面或连接弹窗改了连接方式/地址/串口后，立即复位握手状态，不自动探测
  const {
    connectionMode: globalConnMode,
    serialPort: globalSerialPort,
    baudrate: globalBaudrate,
    networkHost: globalNetworkHost,
    telnetPort: globalTelnetPort,
  } = useDeviceConnection({ numeric: true });

  const globalTargetKey =
    globalConnMode === "serial"
      ? `serial:${normalizeSerialPort(globalSerialPort)}:${globalBaudrate}`
      : `network:${formatNetworkTargetHost(globalNetworkHost)}:${globalTelnetPort}`;

  const internalTargetKeyRef = useRef(globalTargetKey);
  const targetKeyRef = externalTargetKeyRef || internalTargetKeyRef;
  targetKeyRef.current = globalTargetKey;

  const prevGlobalChannelKeysRef = useRef(null);
  if (prevGlobalChannelKeysRef.current === null) {
    prevGlobalChannelKeysRef.current = channelTargetKeys({
      mode: globalConnMode,
      serialPort: globalSerialPort,
      baudrate: globalBaudrate,
      networkHost: globalNetworkHost,
      telnetPort: globalTelnetPort,
    });
  }

  useEffect(() => {
    const prev = prevGlobalChannelKeysRef.current;
    const next = channelTargetKeys({
      mode: globalConnMode,
      serialPort: globalSerialPort,
      baudrate: globalBaudrate,
      networkHost: globalNetworkHost,
      telnetPort: globalTelnetPort,
    });
    if (
      prev.mode === next.mode
      && prev.serialKey === next.serialKey
      && prev.networkKey === next.networkKey
    ) {
      return;
    }
    prevGlobalChannelKeysRef.current = next;
    if (startupEstopRef.current.addressChanged(readUnifiedConnection())) startupEstopRef.current.withdraw();
    const curStatus = connectionStatusRef?.current;
    const wasConnected = Boolean(curStatus?.connected);
    // 已连接时，仅切换通道卡（纯查看）或改了另一通道的地址，不动连接状态也不断开后端
    if (wasConnected && !connectedChannelTargetChanged({ prev, next, statusTargetKey: curStatus?.targetKey })) {
      return;
    }
    const sessionOwnedConnection = Boolean(
      curStatus?.ownedBySession && (canEditOperatorSettingsRef ? canEditOperatorSettingsRef.current : true),
    );
    const resetStatus = {
      connected: false,
      summary: "连接参数已更改，请点击「连接设备」生效",
    };
    setStatusRef.current?.(resetStatus);
    if (shouldAutoDisconnectOnFormChange({ wasConnected, sessionOwnedConnection })) {
      void disconnectControllerConnection(postJsonRef.current).then((result) => {
        if (result?.ok) return;
        // 后端忙碌或断开失败：设备实际仍连着，恢复原连接状态，避免界面显示未连接而后端仍占用
        setStatusRef.current?.((cur) => (cur === resetStatus ? curStatus : cur));
        emitDeviceLog(
          "DEVICE",
          result?.busy
            ? "连接参数已更改，但设备有运行中或待确认的任务，未断开当前连接"
            : `连接参数已更改，但断开当前连接失败：${result?.message || "未知错误"}`,
          "warn",
        );
      });
    }
  }, [
    globalConnMode,
    globalSerialPort,
    globalBaudrate,
    globalNetworkHost,
    globalTelnetPort,
    connectionStatusRef,
    canEditOperatorSettingsRef,
  ]);

  const connectionForm = useMemo(
    () => ({
      connection_mode: globalConnMode,
      port: globalSerialPort,
      baudrate: globalBaudrate,
      network_host: globalNetworkHost,
      network_telnet_port: globalTelnetPort,
    }),
    [globalConnMode, globalSerialPort, globalBaudrate, globalNetworkHost, globalTelnetPort],
  );

  return {
    connectionForm,
    targetKey: globalTargetKey,
    targetKeyRef,
    cancelStartupProbe,
  };
}
